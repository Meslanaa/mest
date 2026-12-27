//! Optimizes one big module in several parts at the same time.
//!
//! More codegen units would also use more cores, but each of them gets its own copy of the inline
//! functions, which makes programs bigger. Here the parts are made from the finished module, so
//! every function is still written once. `PassWrapper.cpp` decides what goes where.

use std::ffi::CString;
use std::hash::Hash;
use std::panic::resume_unwind;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use rustc_codegen_ssa::back::write::{CodegenContext, SharedEmitter, TargetMachineFactoryFn};
use rustc_codegen_ssa::traits::ModuleBufferMethods;
use rustc_codegen_ssa::{CompiledModule, ModuleCodegen};
use rustc_data_structures::jobserver;
use rustc_data_structures::profiling::SelfProfilerRef;
use rustc_data_structures::stable_hash::StableHasher;
use rustc_errors::DiagCtxt;
use rustc_hashes::Hash64;
use rustc_session::config;

use crate::back::llvm_backend::ModuleRefs;
use crate::back::lto::ModuleBuffer;
use crate::back::write::{
    self, AutodiffStage, CodegenDiagnosticsStage, DiagnosticHandlers, codegen,
};
use crate::diagnostics::LlvmError;
use crate::{LlvmCodegenBackend, ModuleLlvm, llvm};

/// LLVM instructions per part, before optimization. Smaller modules stay whole: they are quick to
/// build and profit most from being seen at once.
const PART_SIZE: u64 = 40_000;
/// The same for a program. Splitting it costs almost no size, and nothing else can be built while
/// it is compiled.
const PROGRAM_PART_SIZE: u64 = 20_000;
/// At most 64, see `PassWrapper.cpp`.
const MAX_PARTS: usize = 16;
/// The largest function that a part may take from another part for inlining.
const INLINE_SIZE: u64 = 0;
const STACK_SIZE: usize = 16 * 1024 * 1024;

fn part_size(cgcx: &CodegenContext, is_program: bool) -> u64 {
    match cgcx.split {
        Some(size) if size > 0 => size as u64,
        _ if is_program => PROGRAM_PART_SIZE,
        _ => PART_SIZE,
    }
}

/// Whether a module that has not been optimized yet is worth splitting.
pub(crate) fn worth_splitting_program(
    cgcx: &CodegenContext,
    module: &ModuleCodegen<ModuleLlvm>,
) -> bool {
    module.module_llvm.with_module_refs(|ModuleRefs { llmod, .. }| unsafe {
        llvm::LLVMRustModuleSize(llmod) >= 2 * part_size(cgcx, true)
    })
}

/// Runs the whole optimization pipeline on a module that has not been optimized yet.
fn optimize_whole(
    cgcx: &CodegenContext,
    prof: &SelfProfilerRef,
    shared_emitter: &SharedEmitter,
    module: &ModuleCodegen<ModuleLlvm>,
) {
    let _timer = prof.generic_activity_with_arg("LLVM_module_optimize", &*module.name);
    let dcx = DiagCtxt::new(Box::new(shared_emitter.clone()));
    let config = &cgcx.module_config;
    module.module_llvm.with_module_refs(|module_refs| {
        let _handlers = DiagnosticHandlers::new(
            cgcx,
            shared_emitter,
            module_refs.llcx,
            module,
            CodegenDiagnosticsStage::Opt,
        );
        unsafe {
            write::llvm_optimize(
                cgcx,
                prof,
                dcx.handle(),
                module_refs,
                None,
                None,
                config,
                config.opt_level.unwrap_or(config::OptLevel::No),
                llvm::OptStage::PreLinkNoLTO,
                AutodiffStage::PostAD,
            )
        }
    });
}

pub(crate) fn optimize_and_codegen(
    cgcx: &CodegenContext,
    prof: &SelfProfilerRef,
    shared_emitter: &SharedEmitter,
    tm_factory: TargetMachineFactoryFn<LlvmCodegenBackend>,
    module: ModuleCodegen<ModuleLlvm>,
    is_program: bool,
) -> Vec<CompiledModule> {
    let mut hasher = StableHasher::new();
    module.name.hash(&mut hasher);
    let suffix = CString::new(hasher.finish::<Hash64>().as_u64().to_string()).unwrap();

    let split = module.module_llvm.with_module_refs(|ModuleRefs { llmod, .. }| {
        let _timer = prof.generic_activity_with_arg("LLVM_module_split", &*module.name);
        let parts = unsafe {
            llvm::LLVMRustPrepareParts(
                llmod,
                suffix.as_ptr(),
                part_size(cgcx, is_program),
                MAX_PARTS,
            )
        };
        (parts > 1).then(|| {
            let mut plan = vec![0u8; unsafe { llvm::LLVMRustPlanSize(llmod) }];
            unsafe {
                llvm::LLVMRustPlanParts(
                    llmod,
                    parts,
                    suffix.as_ptr(),
                    INLINE_SIZE,
                    plan.as_mut_ptr(),
                )
            };
            (parts, plan, ModuleBuffer::new(llmod, false))
        })
    });
    let Some((parts, plan, buffer)) = split else {
        optimize_whole(cgcx, prof, shared_emitter, &module);
        return vec![codegen(cgcx, prof, shared_emitter, module, &cgcx.module_config)];
    };
    let name = module.name.clone();
    drop(module);

    let next = AtomicUsize::new(0);
    let work_one = |shared_emitter: &SharedEmitter| -> Option<CompiledModule> {
        let index = next.fetch_add(1, Ordering::Relaxed);
        if index >= parts {
            return None;
        }
        let dcx = DiagCtxt::new(Box::new(shared_emitter.clone()));
        let name = format!("{name}.{index:02}");
        let cname = CString::new(name.as_str()).unwrap();
        let data = buffer.data();
        let tm_factory = tm_factory.clone();
        let llvm_module =
            ModuleLlvm::parse_with(cgcx, tm_factory, &cname, dcx.handle(), |llcx| unsafe {
                llvm::LLVMRustParsePart(
                    llcx,
                    data.as_ptr(),
                    data.len(),
                    cname.as_ptr(),
                    plan.as_ptr(),
                    index,
                )
                .unwrap_or_else(|| write::llvm_err(dcx.handle(), LlvmError::ParseBitcode))
            });
        let module = ModuleCodegen::new_regular(name, llvm_module);
        optimize_whole(cgcx, prof, shared_emitter, &module);
        Some(codegen(cgcx, prof, shared_emitter, module, &cgcx.module_config))
    };

    let helpers = cgcx.parallel.map_or(1, |limit| limit.get()).min(parts) - 1;
    let work_one = &work_one;
    let next = &next;
    thread::scope(|scope| {
        let threads: Vec<_> = (0..helpers)
            .map(|_| {
                let shared_emitter = shared_emitter.clone();
                let work = move || {
                    let client = jobserver::client();
                    let mut done = Vec::new();
                    // This thread already has a token and never waits for the others, so there is
                    // progress even if no token becomes free.
                    let _token = loop {
                        if next.load(Ordering::Relaxed) >= parts {
                            return done;
                        }
                        match client.try_acquire() {
                            Ok(Some(token)) => break token,
                            Ok(None) => thread::sleep(Duration::from_millis(5)),
                            Err(_) => return done,
                        }
                    };
                    while let Some(module) = work_one(&shared_emitter) {
                        done.push(module);
                    }
                    done
                };
                thread::Builder::new()
                    .name(format!("optimize parts of {name}"))
                    .stack_size(STACK_SIZE)
                    .spawn_scoped(scope, work)
                    .expect("failed to spawn work thread")
            })
            .collect();
        let mut done = Vec::new();
        while let Some(module) = work_one(shared_emitter) {
            done.push(module);
        }
        for thread in threads {
            done.extend(thread.join().unwrap_or_else(|panic| resume_unwind(panic)));
        }
        done
    })
}

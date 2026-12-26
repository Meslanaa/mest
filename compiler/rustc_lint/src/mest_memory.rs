//! Lints of the Mest toolchain that point out memory a program does not need.

use rustc_hir::def::Res;
use rustc_hir::def_id::DefId;
use rustc_hir::intravisit::{self, Visitor};
use rustc_hir::{self as hir, BorrowKind, Expr, ExprKind, HirId, MatchSource, Mutability, Node, PatKind};
use rustc_lint_defs::{declare_lint, declare_lint_pass};
use rustc_middle::ty;
use rustc_span::{Symbol, sym};

use crate::diagnostics::{LargeStackArray, NeedlessCollect, WholeFileRead};
use crate::{LateContext, LateLintPass, LintContext};

declare_lint! {
    /// The `needless_collect` lint detects a `Vec` that is built only to be
    /// counted or summed.
    ///
    /// ### Example
    ///
    /// ```rust,compile_fail
    /// #![deny(needless_collect)]
    /// let n = (0..10).filter(|x| x % 2 == 0).collect::<Vec<_>>().len();
    /// ```
    ///
    /// {{produces}}
    ///
    /// ### Explanation
    ///
    /// The iterator can produce the answer itself, without storing every item.
    pub NEEDLESS_COLLECT,
    Allow,
    "a `Vec` that is collected only to be counted or summed"
}

declare_lint! {
    /// The `large_stack_array` lint detects arrays of 512 KiB or more on the stack.
    ///
    /// ### Example
    ///
    /// ```rust,compile_fail
    /// #![deny(large_stack_array)]
    /// let buffer = [0u8; 1_000_000];
    /// # let _ = buffer;
    /// ```
    ///
    /// {{produces}}
    ///
    /// ### Explanation
    ///
    /// The main thread has 1 MiB of stack on Windows and other threads have
    /// 2 MiB by default, so such an array can end the program.
    pub LARGE_STACK_ARRAY,
    Allow,
    "an array large enough to overflow the stack"
}

declare_lint! {
    /// The `whole_file_read` lint detects a file that is read into memory as a
    /// whole and then used only line by line.
    ///
    /// ### Example
    ///
    /// ```rust,compile_fail
    /// #![deny(whole_file_read)]
    /// let text = std::fs::read_to_string("big.log").unwrap();
    /// for line in text.lines() {
    ///     println!("{line}");
    /// }
    /// ```
    ///
    /// {{produces}}
    ///
    /// ### Explanation
    ///
    /// This is fine for small files, so the lint only runs when asked for.
    pub WHOLE_FILE_READ,
    Allow,
    "a file read as a whole but used only line by line"
}

declare_lint_pass!(MestMemory => [NEEDLESS_COLLECT, LARGE_STACK_ARRAY, WHOLE_FILE_READ]);

const STACK_LIMIT: u64 = 512 * 1024;

impl<'tcx> LateLintPass<'tcx> for MestMemory {
    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
        if expr.span.from_expansion() {
            return;
        }
        match expr.kind {
            ExprKind::MethodCall(path, receiver, [], _) => {
                check_collect(cx, expr, path.ident.name, receiver);
                check_lines(cx, expr, receiver);
            }
            ExprKind::Repeat(..) | ExprKind::Array(_) => check_array(cx, expr),
            _ => {}
        }
    }
}

fn is_item(cx: &LateContext<'_>, id: Option<DefId>, name: Symbol) -> bool {
    id.is_some_and(|id| cx.tcx.is_diagnostic_item(name, id))
}

fn method_id(cx: &LateContext<'_>, expr: &Expr<'_>) -> Option<DefId> {
    cx.typeck_results().type_dependent_def_id(expr.hir_id)
}

/// Is this `iterator.collect()` with a `Vec` as the result?
fn collects_vec(cx: &LateContext<'_>, expr: &Expr<'_>) -> bool {
    matches!(expr.kind, ExprKind::MethodCall(..))
        && is_item(cx, method_id(cx, expr), sym::iterator_collect_fn)
        && matches!(cx.typeck_results().expr_ty(expr).kind(), ty::Adt(adt, _) if cx.tcx.is_diagnostic_item(sym::Vec, adt.did()))
}

// `collect().into_iter()` is left alone: starting all threads before joining the
// first one needs it, and so do some borrows.
fn check_collect(cx: &LateContext<'_>, expr: &Expr<'_>, method: Symbol, receiver: &Expr<'_>) {
    let (collect, instead) = match (method.as_str(), receiver.kind) {
        ("len", _) => (receiver, "count()"),
        ("is_empty", _) => (receiver, "next().is_none()"),
        (name @ ("sum" | "product" | "count"), ExprKind::MethodCall(inner, vec, [], _))
            if inner.ident.name.as_str() == "iter" =>
        {
            (vec, match name {
                "sum" => "sum()",
                "product" => "product()",
                _ => "count()",
            })
        }
        _ => return,
    };
    if !collect.span.from_expansion() && collects_vec(cx, collect) {
        cx.emit_span_lint(NEEDLESS_COLLECT, expr.span, NeedlessCollect { collect: collect.span, instead });
    }
}

fn check_array<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
    let ty = cx.typeck_results().expr_ty(expr);
    let Ok(layout) = cx.tcx.layout_of(cx.typing_env().as_query_input(ty)) else { return };
    if layout.size.bytes() < STACK_LIMIT {
        return;
    }
    // Constants and `&[..]` of a constant live in the program file, not on the stack.
    let owner = cx.tcx.hir_enclosing_body_owner(expr.hir_id);
    if cx.tcx.hir_body_const_context(owner).is_some_and(|c| !matches!(c, hir::ConstContext::ConstFn { .. })) {
        return;
    }
    if let Node::Expr(parent) = cx.tcx.parent_hir_node(expr.hir_id) {
        match parent.kind {
            ExprKind::AddrOf(BorrowKind::Ref, Mutability::Not, _) => return,
            // The outer array is reported once.
            ExprKind::Repeat(..) | ExprKind::Array(_) => return,
            _ => {}
        }
    }
    cx.emit_span_lint(LARGE_STACK_ARRAY, expr.span, LargeStackArray { kib: layout.size.bytes() / 1024 });
}

/// Removes `?`, `unwrap()` and similar around a fallible call.
fn peel_result<'tcx>(mut expr: &'tcx Expr<'tcx>) -> &'tcx Expr<'tcx> {
    loop {
        expr = match expr.kind {
            ExprKind::Match(scrutinee, _, MatchSource::TryDesugar(_)) => match scrutinee.kind {
                ExprKind::Call(_, [inner]) => inner,
                _ => return expr,
            },
            ExprKind::MethodCall(path, receiver, _, _)
                if matches!(
                    path.ident.name.as_str(),
                    "unwrap" | "expect" | "unwrap_or_default" | "unwrap_or_else" | "map_err"
                ) =>
            {
                receiver
            }
            _ => return expr,
        };
    }
}

fn reads_file<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) -> Option<&'tcx Expr<'tcx>> {
    let call = peel_result(expr);
    let ExprKind::Call(f, _) = call.kind else { return None };
    let ExprKind::Path(ref path) = f.kind else { return None };
    let id = cx.qpath_res(path, f.hir_id).opt_def_id();
    (is_item(cx, id, sym::fs_read_to_string) || is_item(cx, id, sym::io_read_to_string)).then_some(call)
}

struct Uses {
    local: HirId,
    count: usize,
}

impl<'v> Visitor<'v> for Uses {
    fn visit_expr(&mut self, expr: &'v Expr<'v>) {
        if let ExprKind::Path(hir::QPath::Resolved(None, path)) = expr.kind
            && path.res == Res::Local(self.local)
        {
            self.count += 1;
        }
        intravisit::walk_expr(self, expr);
    }
}

fn check_lines<'tcx>(cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>, receiver: &'tcx Expr<'tcx>) {
    if !is_item(cx, method_id(cx, expr), sym::str_lines) {
        return;
    }
    // Kept or reversed lines need the whole text anyway.
    if let Node::Expr(parent) = cx.tcx.parent_hir_node(expr.hir_id)
        && let ExprKind::MethodCall(path, ..) = parent.kind
        && matches!(path.ident.name.as_str(), "collect" | "rev" | "last" | "next_back")
    {
        return;
    }
    let source = if let ExprKind::Path(hir::QPath::Resolved(None, path)) = receiver.kind
        && let Res::Local(local) = path.res
    {
        let Node::LetStmt(stmt) = cx.tcx.parent_hir_node(local) else { return };
        let (PatKind::Binding(..), Some(init)) = (stmt.pat.kind, stmt.init) else { return };
        let mut uses = Uses { local, count: 0 };
        let owner = cx.tcx.hir_enclosing_body_owner(expr.hir_id);
        uses.visit_expr(cx.tcx.hir_body_owned_by(owner).value);
        if uses.count != 1 {
            return;
        }
        init
    } else {
        receiver
    };
    if let Some(call) = reads_file(cx, source) {
        cx.emit_span_lint(WHOLE_FILE_READ, call.span, WholeFileRead { lines: expr.span });
    }
}

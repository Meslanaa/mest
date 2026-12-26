//! `.mest` main files: Rust without the ceremony around `main`.
//!
//! Items stay items of the crate. The other statements become the body of
//! `main`, where `?` works with any error. Common names from `std` need no `use`.
//! The result is an ordinary Rust crate, so nothing after parsing knows about it.

use rustc_ast::*;
use rustc_errors::PResult;
use rustc_span::{FileName, sym};
use thin_vec::ThinVec;

use super::Parser;
use super::diagnostics::AttemptLocalParseRecovery;
use crate::lexer::StripTokens;
use crate::{exp, new_parser_from_source_str, unwrap_or_emit_fatal};

/// Glob imported, so every name can be shadowed by the program's own.
const PRELUDE: &str = include_str!("mest_prelude.rs");

const MAIN: &str = r#"
fn main() -> ::std::process::ExitCode {
    #[allow(unreachable_code)]
    fn program() -> ::std::result::Result<(), ::std::boxed::Box<dyn ::std::error::Error>> {
        ::std::result::Result::Ok(())
    }
    match program() {
        ::std::result::Result::Ok(()) => ::std::process::ExitCode::SUCCESS,
        ::std::result::Result::Err(error) => {
            ::std::eprintln!("error: {error}");
            ::std::process::ExitCode::FAILURE
        }
    }
}
"#;

impl<'a> Parser<'a> {
    fn parse_mest_template(&self, name: &str, source: &str) -> PResult<'a, ThinVec<Box<Item>>> {
        // The source map returns the earlier file if a name is used twice.
        let name = FileName::Custom(name.into());
        let mut parser = unwrap_or_emit_fatal(new_parser_from_source_str(
            self.psess,
            name,
            source.into(),
            StripTokens::Nothing,
        ));
        Ok(parser.parse_mod(exp!(Eof))?.1)
    }

    /// Parses the main file of a program written in the short form.
    pub fn parse_mest_main(&mut self) -> PResult<'a, Crate> {
        let lo = self.token.span;
        let attrs = self.parse_inner_attributes()?;
        let start = self.token.span;
        let mut items = ThinVec::new();
        let mut stmts = ThinVec::new();
        while self.token != token::Eof {
            let stmt = self.parse_full_stmt(AttemptLocalParseRecovery::No)?;
            match stmt.kind {
                StmtKind::Item(item) => items.push(item),
                StmtKind::Empty => {}
                _ => stmts.push(stmt),
            }
        }
        let spans = ModSpans {
            inner_span: lo.to(self.prev_token.span),
            inject_use_span: start.with_hi(start.lo()),
        };

        if let Some(first) = stmts.first() {
            let written_main = items.iter().find(|item| {
                matches!(&item.kind, ItemKind::Fn(f) if f.ident.name == sym::main)
            });
            if let Some(main) = written_main {
                let mut err = self.dcx().struct_span_err(
                    first.span,
                    "a program has either its own `fn main` or statements outside functions",
                );
                err.span_label(main.span.shrink_to_lo(), "`main` is written here");
                err.help("move this statement into `main`, or remove `fn main` and keep its body");
                return Err(err);
            }
            let mut main = self.parse_mest_template("mest main", MAIN)?;
            if let ItemKind::Fn(main) = &mut main[0].kind
                && let Some(body) = &mut main.body
                && let StmtKind::Item(program) = &mut body.stmts[0].kind
                && let ItemKind::Fn(program) = &mut program.kind
                && let Some(body) = &mut program.body
            {
                let end = body.stmts.pop();
                body.stmts.extend(stmts);
                body.stmts.extend(end);
            }
            items.extend(main);
        }
        items.extend(self.parse_mest_template("mest prelude", PRELUDE)?);
        Ok(Crate { attrs, items, spans, id: DUMMY_NODE_ID, is_placeholder: false })
    }
}

mod ast;
mod check;
mod codegen;
mod diag;
mod exhaust;
mod lexer;
mod names;
mod parser;
mod types;

use codegen::{Codegen, Opts, Target};
use diag::Diag;

const PRELUDE: &str = include_str!("prelude.lx");

fn usage() -> ! {
    eprintln!("luax: a Rust-like language that compiles to Luau\n\nusage:\n  luax build <file.lx>... [-o out.lua] [--target luau|lua54] [--lib]\n  luax check <file.lx>...\n\nSeveral files are compiled together as one program (put host bindings in their own file).\n\n  --lib      export `pub fn`s as a module instead of calling `main()`\n  --target   luau (default) or lua54 (for testing with plain Lua)");
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
    }
    let cmd = args[0].as_str();
    if cmd != "build" && cmd != "check" {
        usage();
    }
    let mut paths: Vec<String> = Vec::new();
    let mut out = None;
    let mut target = Target::Luau;
    let mut lib = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" => {
                i += 1;
                out = args.get(i).cloned();
            }
            "--target" => {
                i += 1;
                target = match args.get(i).map(|s| s.as_str()) {
                    Some("luau") => Target::Luau,
                    Some("lua54") => Target::Lua54,
                    _ => usage(),
                };
            }
            "--lib" => lib = true,
            p if !p.starts_with('-') => paths.push(p.to_string()),
            _ => usage(),
        }
        i += 1;
    }
    if paths.is_empty() {
        usage();
    }
    // Several files are compiled as one program; `files` remembers where each one starts.
    let mut files: Vec<(String, String, u32)> = Vec::new(); // (path, text, first line in the combined text)
    let mut src = String::new();
    let mut line = 1u32;
    for p in &paths {
        let text = match std::fs::read_to_string(p) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: cannot read {}: {}", p, e);
                std::process::exit(1)
            }
        };
        files.push((p.clone(), text.clone(), line));
        line += text.matches('\n').count() as u32 + 1;
        src.push_str(&text);
        src.push('\n');
    }
    let render = |d: &Diag| -> String {
        let f = files.iter().rev().find(|f| f.2 <= d.span.line).unwrap_or(&files[0]);
        let mut d2 = d.clone();
        d2.span.line = d.span.line + 1 - f.2;
        d2.render(&f.0, &f.1)
    };
    let _ = &paths;
    let parse = |text: &str, start: usize| -> Result<(ast::Program, usize), Diag> {
        let toks = lexer::lex(text)?;
        let mut p = parser::Parser::new(toks).with_start_id(start);
        let prog = p.program()?;
        Ok((prog, p.node_count()))
    };
    let (prelude, n1) = match parse(PRELUDE, 0) {
        Ok(x) => x,
        Err(d) => {
            eprint!("internal error in the prelude:\n{}", d.render("prelude.lx", PRELUDE));
            std::process::exit(70)
        }
    };
    let (user, n2) = match parse(&src, n1) {
        Ok(x) => x,
        Err(d) => {
            eprint!("{}", render(&d));
            std::process::exit(1)
        }
    };
    let mut ck = check::Checker::new(n2);
    ck.declare(&prelude, 1);
    ck.declare(&user, 0);
    ck.check_bodies(&prelude, 1);
    ck.check_bodies(&user, 0);
    ck.finish();
    if !ck.errors.is_empty() {
        let mut shown = 0;
        for (which, d) in &ck.errors {
            if *which == 1 {
                eprint!("internal error in the prelude:\n{}", d.render("prelude.lx", PRELUDE));
            } else {
                eprint!("{}\n", render(d));
            }
            shown += 1;
        }
        eprintln!("error: aborting due to {} previous error{}", shown, if shown == 1 { "" } else { "s" });
        std::process::exit(1);
    }
    if cmd == "check" {
        return;
    }
    let cg = Codegen::new(&ck, Opts { target, lib });
    match cg.generate(&user) {
        Ok(code) => match out {
            Some(o) => std::fs::write(o, code).expect("write output"),
            None => print!("{}", code),
        },
        Err(ds) => {
            for d in ds {
                eprint!("{}\n", render(&d));
            }
            std::process::exit(1)
        }
    }
}

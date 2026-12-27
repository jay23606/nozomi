//! `nozomi build --debug` compiles only what changed since the last time. The program has to
//! be the one that a build from nothing makes.

use nozomi_compiler::disk::for_test;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;

/// A project in a folder of its own, so what is kept of it is in its `target`.
struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Project {
        let root = for_test(&format!("changes-{name}"));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("package.toml"), "[package]\nname = \"big\"\n").unwrap();
        Project(root)
    }

    fn write(&self, source: &str) {
        std::fs::write(self.0.join("src/main.nz"), source).unwrap();
    }

    fn command(&self) -> Command {
        let mut build = Command::new(env!("CARGO_BIN_EXE_nozomi"));
        build.args(["build", "--debug"]).current_dir(&self.0);
        build
    }

    /// Builds the program, and says what it does.
    fn build_and_run(&self) -> (String, String) {
        let built = self.command().output().unwrap();
        assert!(built.status.success(), "{}", text(&built.stderr));
        let Output { stdout, stderr, .. } = Command::new(self.0.join("target/debug/big")).output().unwrap();
        (text(&stdout), text(&stderr))
    }

    fn kept(&self) -> PathBuf {
        self.0.join("target/nozomi/changes")
    }

    /// The machine code that `rustc` keeps, and when it was made.
    fn machine_code(&self) -> HashMap<String, SystemTime> {
        let is_code = |f: &PathBuf| f.extension().is_some_and(|e| e == "o") && f.iter().any(|part| part == "compiled");
        let mut code = HashMap::new();

        // The files of the build before may still be there.
        for file in files_in(&self.kept()).into_iter().filter(is_code) {
            let made = file.metadata().unwrap().modified().unwrap();
            let newest = code.entry(name_of(&file)).or_insert(made);
            *newest = made.max(*newest);
        }

        code
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn name_of(file: &Path) -> String {
    file.file_name().unwrap().to_string_lossy().into_owned()
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|f| f.path());
    all.flat_map(|f| if f.is_dir() { files_in(&f) } else { vec![f] }).collect()
}

/// Every function calls the one before it. The middle one has `body`, and the first one stops
/// the program after a while.
fn program(functions: usize, body: &str) -> String {
    let middle = functions / 2;
    let function = |n: usize| match n {
        0 => "let f0 (x: u32) : u32 = 1000 / (x - 7)\n\n".to_string(),
        n if n == middle => format!("let f{n} (x: u32) : u32 =\n{body}\n\n"),
        n => format!("let f{n} (x: u32) : u32 =\n  let y = f{} x\n  y + {}\n\n", n - 1, n % 9),
    };
    let all: String = (0..functions).map(function).collect();
    let last = functions - 1;
    format!("{all}let main () =\n  print (f{last} 8)\n  print (f{last} 7)\n")
}

/// Changes one body in some ways, and compares each program with one made from nothing.
#[test]
fn a_change_of_a_big_program_is_in_it() {
    let functions = 1000;
    let project = Project::new("change");
    let before = functions / 2 - 1;
    let bodies = [
        format!("  f{before} x + 1"),
        format!("  f{before} x + 2"),
        format!("  // One more line moves the places of all that follows.\n  let y = f{before} x\n  y * 2"),
        format!("  let text = \"number #{{x}}\"\n  print text\n  f{before} x"),
    ];
    let mut seen = Vec::new();

    for body in &bodies {
        project.write(&program(functions, body));
        let changed = project.build_and_run();
        let _ = std::fs::remove_dir_all(project.kept());
        assert_eq!(changed, project.build_and_run(), "{body}");
        assert!(changed.1.contains("main.nz:1"), "the calls aren't there: {}", changed.1);
        seen.push(changed);
    }

    seen.dedup();
    assert_eq!(seen.len(), bodies.len());
}

/// It would only make the first build slower.
#[test]
fn a_small_program_keeps_nothing() {
    let project = Project::new("small");
    project.write(&program(20, "  f9 x + 1"));
    project.build_and_run();
    assert!(!project.kept().exists());
}

/// An optimized program is made from nothing.
#[test]
fn a_build_without_debug_keeps_nothing() {
    let project = Project::new("optimized");
    project.write(&program(300, "  f149 x + 1"));
    let built = Command::new(env!("CARGO_BIN_EXE_nozomi")).arg("build").current_dir(&project.0).output().unwrap();
    assert!(built.status.success() && !project.kept().exists(), "{}", text(&built.stderr));
}

#[test]
fn what_did_not_change_is_not_compiled_again() {
    let project = Project::new("again");
    project.write(&program(1000, "  f499 x + 1"));
    project.build_and_run();
    let before = project.machine_code();
    project.write(&program(1000, "  f499 x + 2"));
    project.build_and_run();
    let after = project.machine_code();
    let same = after.iter().filter(|(name, made)| before.get(*name) == Some(made)).count();
    assert!(after.len() > 10, "{}", after.len());
    assert!(same * 10 >= after.len() * 7 && same < after.len(), "{same} of {}", after.len());
}

/// The Rust code of a function doesn't depend on how many names the others have.
#[test]
fn a_new_name_changes_only_its_function() {
    let project = Project::new("name");
    let functions = |body: &str| -> Vec<String> {
        project.write(&program(20, body));
        let built = project.command().args(["--rust", "src/main.nz"]).output().unwrap();
        assert!(built.status.success(), "{}", text(&built.stderr));
        let code = text(&built.stdout);
        let all = code.split("\nfn ").skip(1).map(|f| f.split("\n}\n").next().unwrap().to_string());
        all.filter(|f| f.starts_with('f') && f[1..].starts_with(|c: char| c.is_ascii_digit())).collect()
    };
    let before = functions("  let y = f9 x\n  y + 1");
    let after = functions("  let (y, z) = (f9 x, 1)\n  y + z");
    assert_eq!((before.len(), after.len()), (20, 20));
    let changed: Vec<_> = before.iter().zip(&after).filter(|(old, new)| old != new).collect();
    assert_eq!(changed.len(), 1, "{changed:#?}");
}

/// The 10,000 lines of `nozomi bench --compile`, where each change is in one file of a hundred
/// lines. All but a few parts of the generated Rust stay the same, and so does their machine code.
#[test]
fn a_change_stays_in_its_part_of_a_big_program() {
    let project = Project::new("parts");
    let source = |name: &str| project.0.join("src").join(name);
    let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../benches/compile");
    let part = std::fs::read_to_string(templates.join("part.nz")).unwrap().replace("EDIT", "3");
    let write = |n: usize, text: &str| {
        std::fs::write(source(&format!("part{n:04}.nz")), text.replace("NNNN", &format!("{n:04}"))).unwrap();
    };
    std::fs::copy(templates.join("shared.nz"), source("shared.nz")).unwrap();
    (0..100).for_each(|n| write(n, &part));
    let modules: String = (0..100).map(|n| format!("mod Part{n:04}\n")).collect();
    let calls: String = (0..100).map(|n| format!("  sum = Part{n:04}.run{n:04} sum\n")).collect();
    project.write(&format!("mod Shared\n{modules}\nlet main () =\n  let mut sum: u64 = 1\n{calls}  print sum\n"));

    let build = || {
        project.build_and_run();
        let files = files_in(&project.kept()).into_iter().filter(|f| f.extension().is_some_and(|e| e == "rs"));
        let rust: HashMap<_, _> = files.map(|f| (name_of(&f), std::fs::read_to_string(&f).unwrap())).collect();
        (rust, project.machine_code())
    };
    let put = "    book.put order\n";
    let longer: String = (0..30).map(|n| format!("    print (order.id + {n})\n")).collect();
    let add = "impl BookNNNN\n  let add &mut self (name: String) =\n    self.by_name[name] += 1\n\n";
    let new_type = "struct ExtraNNNN\n  n: u64\n\nlet fillNNNN";
    let costs = "impl Priced for u16\n  let cost &self = 1\n  let label &self = \"n\"\n\nstruct BookNNNN";
    let numbers = "    let numbers: Vector<u16> = [3, 4]\n    print (total numbers)\n";
    let map = "    let mut seen: Map<u16, u8> = Map.new\n    seen[3] = 4\n    print seen.len\n";
    let changes = [
        ("a longer function", vec![(put, longer + put)]),
        ("a method", vec![("impl BookNNNN\n", add.into()), (put, format!("{put}    book.add \"tea\"\n"))]),
        ("a type", vec![("let fillNNNN", new_type.into()), ("% 7 + 3)", "% 7 + (ExtraNNNN { n: 3 }).n)".into())]),
        ("a call with other types", vec![("struct BookNNNN", costs.into()), (put, format!("{numbers}{put}"))]),
        ("a Map with other types", vec![(put, format!("{map}{put}"))]),
    ];
    let changed = |edits: &[(&str, String)]| {
        edits.iter().fold(part.clone(), |text, (old, new)| {
            assert!(text.contains(old), "{old}");
            text.replacen(old, new, 1)
        })
    };

    let modules = || -> Vec<String> {
        let built = project.command().args(["--rust", "src/main.nz"]).output().unwrap();
        assert!(built.status.success(), "{}", text(&built.stderr));
        text(&built.stdout).split("\nmod part_").map(|part| part.split("\n}\n\n}\n").next().unwrap().into()).collect()
    };
    let same = modules();

    for n in (5..100).step_by(10) {
        write(n, &changed(&changes[0].1));
        let different = modules().iter().skip(1).filter(|part| !same.contains(part)).count();
        assert!((1..=4).contains(&different), "{different} parts are different after a change in {n}");
        write(n, &part);
    }

    let mut before = build();

    for (what, edits) in changes {
        write(50, &changed(&edits));
        let after = build();
        let parts = after.0.iter().filter(|(name, text)| before.0.get(*name) != Some(text)).count();
        let compiled = after.1.iter().filter(|(name, made)| before.1.get(*name) != Some(made)).count();
        let (all_parts, all) = (after.0.len(), after.1.len());
        assert!(all_parts > 30 && all > 150, "{all_parts} parts and {all} of machine code");
        assert!(parts <= 6, "{what}: {parts} of {all_parts} parts are different");
        assert!(compiled * 6 <= all, "{what}: {compiled} of {all} are compiled again");
        before = after;
    }
}

/// On a Mac, a program reads its line numbers from files that the build keeps.
#[test]
fn a_copy_of_an_older_program_shows_its_own_lines() {
    let project = Project::new("copy");
    project.write(&program(300, "  f149 x + 1"));
    let expected = project.build_and_run();
    let copy = project.0.join("copy");
    std::fs::copy(project.0.join("target/debug/big"), &copy).unwrap();
    project.write(&program(300, "  let y = f149 x\n  let z = y + 1\n  z + 1"));
    assert_ne!(project.build_and_run(), expected);
    let out = Command::new(&copy).output().unwrap();
    assert_eq!((text(&out.stdout), text(&out.stderr)), expected);
}

/// An editor and a person may build the same project.
#[test]
fn two_builds_at_the_same_time_work() {
    let project = Project::new("together");
    project.write(&program(300, "  f149 x + 1"));
    let builds: Vec<_> = (0..4)
        .map(|n| project.command().args(["src/main.nz", "-o", &format!("program{n}")]).spawn().unwrap())
        .collect();

    for (n, mut build) in builds.into_iter().enumerate() {
        assert!(build.wait().unwrap().success());
        let out = Command::new(project.0.join(format!("program{n}"))).output().unwrap();
        assert!(!text(&out.stdout).is_empty());
    }
}

/// A build may be stopped while it writes, or the disk be full.
#[test]
fn a_broken_file_is_no_problem() {
    let project = Project::new("broken");
    project.write(&program(300, "  f149 x + 1"));
    let expected = project.build_and_run();

    for file in files_in(&project.kept()) {
        let half = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, &half[..half.len() / 2]).unwrap();
    }

    assert_eq!(project.build_and_run(), expected);
}

/// The errors of `rustc`, for a program that it can't compile, still say where they are.
#[test]
fn a_program_with_a_mistake_builds_after_it_is_fixed() {
    let project = Project::new("mistake");
    project.write(&program(300, "  f149 y"));
    let built = project.command().output().unwrap();
    assert!(!built.status.success() && text(&built.stderr).contains("`y`"), "{}", text(&built.stderr));
    project.write(&program(300, "  f149 x"));
    assert!(!project.build_and_run().0.is_empty());
}

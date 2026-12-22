//! Turns the way a game ended into something its owner can act on.
use crate::mods::{Entry, culprit};
use serde::Serialize;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

/// What the page gets of a report; a normal one is about 20 KB.
const LONGEST: usize = 64 << 10;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Crash {
    pub title: String,
    pub advice: String,
    #[serde(rename = "mod")]
    pub by: Option<String>,
    pub report: String,
}

/// What is left of a game that ended by itself.
pub struct Evidence {
    pub exit: ExitStatus,
    pub log: Vec<String>,
    /// The game's own crash report, or else Java's.
    pub report: Option<String>,
    /// Whether it had nearly used up its memory limit when last seen.
    pub full: bool,
    pub mods: Vec<Entry>,
}

impl Crash {
    fn new(title: impl Into<String>, advice: impl Into<String>) -> Self {
        Self { title: title.into(), advice: advice.into(), by: None, report: String::new() }
    }
}

/// The text between two marks.
fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &text[text.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

/// IDs of mods that Fabric or Mixin blame by name.
fn blamed(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in text.lines() {
        // Could not execute entrypoint stage 'main' due to errors, provided by 'id' at 'some.Class'!
        ids.extend(between(line, "provided by '", "'").map(str::to_owned));
        // Mixin apply for mod id failed id.mixins.json:SomeMixin from mod id -> ...
        ids.extend(between(line, "Mixin apply for mod ", " failed").map(str::to_owned));
        // handler$zza000$id$method, which Mixin puts into the game's own classes
        for start in ["handler$", "redirect$", "modify$", "wrapOperation$", "modifyExpressionValue$", "modifyReturnValue$", "wrapWithCondition$"] {
            ids.extend(line.split_once(start).and_then(|(_, rest)| rest.split('$').nth(1)).map(str::to_owned));
        }
    }
    ids
}

/// The classes in a stack trace that belong neither to Java nor to the game, the innermost first.
fn classes(text: &str) -> Vec<String> {
    let frames = text.lines().filter_map(|l| l.trim_start().strip_prefix("at "));
    let names = frames.filter_map(|f| {
        let method = f.split('(').next()?.rsplit('/').next()?;
        Some(method.rsplit_once('.')?.0.to_owned())
    });
    let known = ["java.", "javax.", "jdk.", "sun.", "com.sun.", "net.minecraft.", "com.mojang.", "net.fabricmc.loader.", "org.spongepowered.", "org.lwjgl.", "io.netty.", "com.google.", "it.unimi."];
    names.filter(|n| !known.iter().any(|k| n.starts_with(k))).collect()
}

/// Fabric's list of what is missing, as plain sentences, and the mod that asks for it if there is only one.
fn incompatible(log: &str) -> Option<(Vec<String>, Option<String>)> {
    let after = &log[log.find("Some of your mods are incompatible with the game or each other")?..];
    let bullet = |line: &str| line.trim_start().strip_prefix("- ").map(str::to_owned);
    // The proposed solution comes first and is what the owner needs; the details repeat it.
    let solutions = after.lines().skip(1).skip_while(|l| bullet(l).is_none()).map_while(bullet).collect();
    // - Mod 'Name' (id) 1.0.0 requires ...
    let mut ids: Vec<_> = after.lines().filter_map(|l| between(l.trim_start().strip_prefix("- Mod '")?, "' (", ")")).collect();
    ids.dedup();
    Some((solutions, if let [id] = ids[..] { Some(id.to_owned()) } else { None }))
}

pub fn explain(evidence: &Evidence) -> Crash {
    let log = evidence.log.join("\n");
    let report = evidence.report.as_deref().unwrap_or_default();
    let mut crash = judge(evidence, &log, report);
    let text = if report.is_empty() { evidence.log[evidence.log.len().saturating_sub(80)..].join("\n") } else { report.to_owned() };
    crash.report = text[..text.floor_char_boundary(LONGEST)].to_owned();
    crash
}

fn judge(evidence: &Evidence, log: &str, report: &str) -> Crash {
    let either = |what: &str| report.contains(what) || log.contains(what);
    if let Some((solutions, by)) = incompatible(log) {
        let what = if solutions.is_empty() { "The mods page shows which mod needs what.".into() } else { format!("Fabric suggests: {}", solutions.join(" ")) };
        return Crash { by, ..Crash::new("Some mods do not fit together", format!("{what} You can also turn off the mod that asks for it.")) };
    }
    if either("Unrecognized VM option") || either("Unrecognized option:") || either("Could not create the Java Virtual Machine") && !either("reserve enough space") {
        return Crash::new("Java did not accept its arguments", "Check the Java arguments in the settings, or clear them, and start again.");
    }
    if either("There is insufficient memory for the Java Runtime Environment") || either("Could not reserve enough space") {
        return Crash::new("The server does not have enough free memory", "Lower the memory in the settings, or stop other programs on the server, and start again.");
    }
    if either("java.lang.OutOfMemoryError") {
        return Crash::new("The game ran out of memory", "Give it more memory in the settings, or lower the view distance, and start again. Mods and large resource packs need more too.");
    }
    if evidence.exit.signal() == Some(9) || evidence.exit.code() == Some(137) {
        let (title, advice) = if evidence.full {
            ("The game used more memory than it was allowed", "It was stopped to protect the rest of the server. Lower the memory or the view distance in the settings: Java needs about 1 GB on top. A mod can also be the reason.")
        } else {
            ("The system stopped the game", "The server most likely ran out of memory. Lower the memory in the settings, or stop other programs on the server, and start again.")
        };
        return Crash::new(title, advice);
    }
    if either("No daemon at ") {
        return Crash::new("The game could not connect to Web Launcher", "Start it again. If this goes on, restart Web Launcher.");
    }
    if either("UnsatisfiedLinkError") || either("Failed to load a library") {
        return Crash::new("A system library is missing", "Repair the installation. If this goes on, the server's Linux may be too old, or not use glibc (Alpine does not).");
    }

    // The log also has harmless errors from before, so it only counts where the report says nothing.
    let source = if report.is_empty() { log.rfind("Exception").map_or("", |at| &log[log[..at].rfind('\n').unwrap_or(0)..]) } else { report.split("-- System Details --").next().unwrap_or(report) };
    let mut ids = blamed(source);
    ids.extend(blamed(log).into_iter().filter(|_| report.is_empty() || evidence.log.iter().any(|l| l.contains("Mixin apply for mod"))));
    if let Some((id, name)) = culprit(&evidence.mods, &ids, &classes(source)) {
        let crash = Crash::new(format!("The mod {name} crashed the game"), format!("Update {name} or turn it off on the mods page, then start again. If it still crashes, another mod may not get along with it."));
        return Crash { by: Some(id), ..crash };
    }
    if report.contains("A fatal error has been detected by the Java Runtime Environment") {
        return Crash::new("Java itself crashed", "Start the game again. If it happens again, clear the Java arguments, turn off mods one by one, and repair the installation.");
    }
    if either("Could not find or load main class") || either("NoClassDefFoundError: net/minecraft") || either("Error occurred during initialization of boot layer") {
        return Crash::new("Files of the game are missing", "Repair the installation, then start again.");
    }
    let mods = evidence.mods.iter().filter(|e| e.enabled).count();
    let hint = if mods > 0 { "If it happens again, turn off half of the mods to find out whether one of them is the reason." } else { "If it happens again, repair the installation." };
    match between(report, "\nDescription: ", "\n") {
        Some(what) => Crash::new(format!("The game crashed: {what}"), format!("Start it again. {hint}")),
        None => {
            let how = match (evidence.exit.code(), evidence.exit.signal()) {
                (_, Some(signal)) => format!(" (signal {signal})"),
                (Some(code), _) if code != 0 => format!(" (exit code {code})"),
                _ => String::new(),
            };
            Crash::new(format!("The game ended unexpectedly{how}"), format!("The last lines of the log may say why. Start it again. {hint}"))
        }
    }
}

/// When Java could not even be started.
pub fn no_java(error: &std::io::Error) -> Crash {
    let advice = match error.kind() {
        std::io::ErrorKind::NotFound => "Repair the installation. If this goes on, this Linux does not use glibc, which Minecraft's Java needs (Alpine does not have it).",
        std::io::ErrorKind::PermissionDenied => "The server does not allow programs to run from Web Launcher's folder. Move the folder to a disk that is not mounted with noexec.",
        _ => "Repair the installation, then start again.",
    };
    Crash { report: error.to_string(), ..Crash::new("Java could not be started", advice) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jar::tests::jar;
    use crate::mods::Mods;
    use crate::testing::Folder;

    fn case(code: i32, log: &str, report: Option<&str>, mods: Vec<Entry>) -> Crash {
        explain(&Evidence { exit: ExitStatus::from_raw(code), log: log.lines().map(str::to_owned).collect(), report: report.map(str::to_owned), full: true, mods })
    }

    #[test]
    fn explains_the_usual_ends() {
        assert!(case(9, "", None, vec![]).title.contains("more memory than it was allowed"));
        assert!(case(1 << 8, "x\njava.lang.OutOfMemoryError: Java heap space", None, vec![]).title.contains("ran out of memory"));
        assert!(case(1 << 8, "Unrecognized VM option 'Foo'\nError: Could not create the Java Virtual Machine.", None, vec![]).title.contains("arguments"));
        assert_eq!(case(1 << 8, "a\nb", None, vec![]).report, "a\nb");
        let crash = case(255 << 8, "", Some("---- Minecraft Crash Report ----\nDescription: Ticking entity\n\njava.lang.NullPointerException\n\tat net.minecraft.A.b(A.java:1)\n"), vec![]);
        assert_eq!(crash.title, "The game crashed: Ticking entity");
    }

    #[test]
    fn passes_on_what_fabric_suggests() {
        let log = "[14:46:44] [main/ERROR]: Incompatible mods found!
net.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!
A potential solution has been determined, this may resolve your problem:
\t - Install somelib, any version.
More details:
\t - Mod 'Needy Mod' (needy) 1.0.0 requires any version of somelib, which is missing!
\tat net.fabricmc.loader.impl.FormattedException.ofLocalized(FormattedException.java:51)";
        let crash = case(1 << 8, log, None, vec![]);
        assert!(crash.advice.starts_with("Fabric suggests: Install somelib, any version. You can"), "{}", crash.advice);
        assert_eq!(crash.by.as_deref(), Some("needy"));
    }

    #[test]
    fn finds_the_mod() {
        let folder = Folder::new();
        let mods = Mods::open(&folder.0, &folder.0, &folder.0).unwrap();
        std::fs::write(folder.0.join("mods/a.jar"), jar(&[("fabric.mod.json", br#"{"id":"good","name":"Good","version":"1"}"#), ("org/good/Main.class", b"")])).unwrap();
        std::fs::write(folder.0.join("mods/b.jar"), jar(&[("fabric.mod.json", br#"{"id":"bad","name":"Bad","version":"1"}"#), ("org/bad/Main.class", b"")])).unwrap();
        let entries = || mods.scan().unwrap();
        let trace = "Description: Rendering\n\njava.lang.IllegalStateException: x\n\tat java.base/java.util.List.of(List.java:1)\n\tat knot//net.minecraft.A.b(A.java:1)\n\tat knot//org.bad.Main.run(Main.java:3)\n\tat knot//org.good.Main.run(Main.java:3)\n";
        assert_eq!(case(256, "", Some(trace), entries()).by.as_deref(), Some("bad"));
        let entrypoint = "java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'good' at 'org.good.Main'!";
        assert_eq!(case(256, entrypoint, None, entries()).by.as_deref(), Some("good"));
        let handler = "Description: Rendering\n\njava.lang.IllegalStateException: x\n\tat knot//net.minecraft.A.handler$zza000$bad$tick(A.java:1)\n";
        let crash = case(256, "", Some(handler), entries());
        assert_eq!((crash.by.as_deref(), crash.title.as_str()), (Some("bad"), "The mod Bad crashed the game"));
    }

    #[test]
    fn long_traces_do_not_take_long() {
        let folder = Folder::new();
        let mods = Mods::open(&folder.0, &folder.0, &folder.0).unwrap();
        let classes: Vec<_> = (0..500).map(|i| format!("org/m/C{i}.class")).collect();
        for i in 0..40 {
            let json = format!(r#"{{"id":"m{i}","version":"1"}}"#);
            let mut files = vec![("fabric.mod.json", json.as_bytes())];
            files.extend(classes.iter().map(|c| (c.as_str(), &b""[..])));
            std::fs::write(folder.0.join(format!("mods/{i}.jar")), jar(&files)).unwrap();
        }
        let trace = format!("Description: x\n\njava.lang.StackOverflowError\n{}", "\tat knot//org.lib.A.a(A.java:1)\n\tat knot//org.lib.B.b(B.java:1)\n".repeat(512));
        let entries = mods.scan().unwrap();
        let began = std::time::Instant::now();
        assert_eq!(case(256, "", Some(&trace), entries).by, None);
        assert!(began.elapsed().as_secs() < 2, "{:?}", began.elapsed());
    }
}

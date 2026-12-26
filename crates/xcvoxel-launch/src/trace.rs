//! Reads the stack traces of Java.

use std::sync::LazyLock;

use regex::Regex;

/// Longest message of an exception. Those of mixins have several lines.
const MAX_MESSAGE_LINES: usize = 24;

/// One call that was going on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub class: String,
    pub method: String,
    /// Such as `Main.java:12`.
    pub place: String,
    /// Mod the class belongs to, if the loader wrote it down.
    pub mod_id: Option<String>,
    /// The code is not the class's own, but was added by a mixin of this mod.
    pub mixin_of: Option<String>,
}

/// An exception and where it happened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exception {
    pub class: String,
    pub message: String,
    pub frames: Vec<Frame>,
}

impl Exception {
    /// The class without its package.
    pub fn name(&self) -> &str {
        self.class.rsplit(['.', '$']).next().unwrap_or(&self.class)
    }
}

macro_rules! pattern {
    ($name:ident, $regex:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($regex).expect("valid regex"));
    };
}

pattern!(
    HEADER,
    r#"^(?:Caused by: |Exception in thread "[^"]*" )?((?:[\w$]+\.)+[A-Z][\w$]*)(?:: ?(.*))?$"#
);
// Mixin gives the methods it adds names such as `handler$zfa000$sodium$onInit`.
pattern!(MIXIN_METHOD, r"\$[a-z]{3}\d{3}\$([a-z][a-z0-9_\-]*)\$");
// Frames of Java in the report of a crash in native code.
pattern!(NATIVE_REPORT_FRAME, r"^[Jj]\s.*?((?:[\w$]+\.)+[\w$]+)\.([\w$<>]+)\(");

impl Frame {
    /// Read a line such as `at knot//net.example.Main.run(Main.java:12)`.
    pub fn parse(line: &str) -> Option<Self> {
        let call = line.trim_start().strip_prefix("at ")?;
        let (path, place) = call.split_once('(')?;
        let place = place.split(')').next().unwrap_or(place).to_string();
        let (owner, method) = path.rsplit_once('.')?;
        // Class loaders and modules are in front, and hidden classes end with their address.
        let owner = owner.split("/0x").next().unwrap_or(owner);
        let mut parts = owner.rsplit('/');
        let class = parts.next().unwrap_or_default().to_string();
        let module = parts.find_map(|part| part.split_once('@')).map(|(module, _)| module);
        let is_mod = |module: &&str| {
            !module.starts_with("java.") && !module.starts_with("jdk.") && *module != "minecraft"
        };
        let mixin_of = MIXIN_METHOD.captures(method).map(|found| found[1].to_string());
        Some(Self {
            class,
            method: method.to_string(),
            place,
            mod_id: module.filter(is_mod).map(str::to_string),
            mixin_of,
        })
    }
}

fn is_frame(line: &str) -> bool {
    line.trim_start().starts_with("at ")
}

/// What went wrong according to a stack trace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trace {
    /// An exception and what led to it. The last one is where it all began.
    pub chain: Vec<Exception>,
    /// Other things that went wrong at the same time.
    pub others: Vec<Vec<Exception>>,
}

/// Read the exception that starts in the first line.
fn parse(lines: &[&str]) -> Option<Trace> {
    let mut trace = Trace::default();
    let mut ix = 0;
    while let Some(line) = lines.get(ix) {
        ix += 1;
        if let Some(first) = line.strip_prefix("\tSuppressed: ") {
            let rest = lines[ix..]
                .iter()
                .take_while(|line| line.starts_with('\t') && !line.starts_with("\tSuppressed: "));
            let rest = rest.map(|line| line.strip_prefix('\t').unwrap_or(line));
            let block: Vec<&str> = [first].into_iter().chain(rest).collect();
            trace.others.extend(parse(&block).map(|other| other.chain));
            ix += block.len() - 1;
        } else if is_frame(line) {
            if let Some(last) = trace.chain.last_mut() {
                last.frames.extend(Frame::parse(line));
            }
        } else if line.trim_start().starts_with("... ") {
            // As in the exception before.
        } else if trace.chain.is_empty() || line.starts_with("Caused by: ") {
            let found = HEADER.captures(line)?;
            let mut message = found.get(2).map(|text| text.as_str()).unwrap_or("").to_string();
            let more = lines[ix..].iter().take(MAX_MESSAGE_LINES).take_while(|line| {
                !is_frame(line) && !line.starts_with("Caused by: ") && !line.starts_with('[')
            });
            let mut more: Vec<&str> = more.copied().collect();
            if !lines.get(ix + more.len()).is_some_and(|line| is_frame(line)) {
                // Without a call below it, the first line only looks like an exception.
                if trace.chain.is_empty() {
                    return None;
                }
                more.clear();
            }
            ix += more.len();
            for line in more.into_iter().filter(|line| !line.trim().is_empty()) {
                message.push('\n');
                message.push_str(line.trim_end());
            }
            let class = found[1].to_string();
            trace.chain.push(Exception { class, message, frames: Vec::new() });
        } else {
            break;
        }
    }
    (!trace.chain.is_empty()).then_some(trace)
}

/// What a report says about a crash of Java itself.
fn of_java_report(lines: &[&str]) -> Option<Trace> {
    let start = lines.iter().position(|line| line.starts_with("# Problematic frame:"))?;
    let place = lines.get(start + 1).map_or("", |line| line.trim_start_matches(['#', ' ']));
    let what = lines[..start].iter().find_map(|line| line.strip_prefix("#  ")).unwrap_or("Crash");
    let frames = lines.iter().filter_map(|line| NATIVE_REPORT_FRAME.captures(line));
    let frames = frames.map(|found| Frame {
        class: found[1].to_string(),
        method: found[2].to_string(),
        ..Frame::default()
    });
    let exception = Exception {
        class: what.split(" (").next().unwrap_or(what).to_string(),
        message: place.to_string(),
        // The lists of recent events further down look the same.
        frames: frames.take(60).collect(),
    };
    Some(Trace { chain: vec![exception], others: Vec::new() })
}

/// The exception a crash report is about.
fn of_report(report: &str) -> Option<Trace> {
    let lines: Vec<&str> = report.lines().collect();
    if let Some(trace) = of_java_report(&lines) {
        return Some(trace);
    }
    let start = lines.iter().position(|line| line.starts_with("Description: "))?;
    let end = lines.iter().position(|line| line.starts_with("A detailed walkthrough"));
    let body = &lines[start + 1..end.unwrap_or(lines.len()).max(start + 1)];
    (0..body.len()).find_map(|ix| parse(&body[ix..]))
}

/// The exception that ended a game: that of its crash report, or the last one in its log.
pub fn last_exception(lines: &[String], report: Option<&str>) -> Trace {
    if let Some(trace) = report.and_then(of_report) {
        return trace;
    }
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut starts = (0..lines.len()).rev().filter(|ix| {
        let is_start = !is_frame(lines[*ix]) && !lines[*ix].starts_with("Caused by: ");
        is_start && HEADER.is_match(lines[*ix])
    });
    starts.find_map(|ix| parse(&lines[ix..])).unwrap_or_default()
}

/// Names of the threads that kept a game from ending, in the report the game writes about that.
pub fn waiting_threads(report: &str) -> Vec<String> {
    let threads = report.lines().filter_map(|line| line.strip_prefix('"')?.split_once('"'));
    // Java does not wait for those in the background, and this one does the waiting.
    let waited_for = threads.filter(|(name, about)| {
        about.contains(" Id=") && !about.contains(" daemon ") && *name != "DestroyJavaVM"
    });
    waited_for.map(|(name, _)| name.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_of_all_loaders_are_understood() {
        let frame = |line| Frame::parse(line).expect(line);
        let plain = frame("\tat net.minecraft.client.main.Main.main(Main.java:248)");
        assert_eq!(
            (plain.class.as_str(), plain.method.as_str()),
            ("net.minecraft.client.main.Main", "main")
        );
        assert_eq!((plain.place.as_str(), plain.mod_id), ("Main.java:248", None));

        let fabric = frame(
            "\tat knot//net.minecraft.Game.wrapOperation$cfg000$fabric-screen-api-v1$onGui(Game.java:2460)",
        );
        assert_eq!(fabric.class, "net.minecraft.Game");
        assert_eq!(fabric.mixin_of.as_deref(), Some("fabric-screen-api-v1"));

        let neoforge = frame(
            "\tat TRANSFORMER/create@6.0.1/com.simibubi.create.Foo.tick(Foo.java:12) ~[create.jar%23245!/:6.0.1] {re:mixin}",
        );
        assert_eq!(neoforge.class, "com.simibubi.create.Foo");
        assert_eq!(neoforge.mod_id.as_deref(), Some("create"));
        let game = frame("\tat TRANSFORMER/minecraft@1.21.1/net.minecraft.Game.run(Game.java:1)");
        assert_eq!(game.mod_id, None);
        let java = frame("\tat java.base@25.0.1/java.lang.Thread.run(Thread.java:1474)");
        assert_eq!((java.class.as_str(), java.mod_id), ("java.lang.Thread", None));
        let hidden = frame("\tat knot//a.b.C$$Lambda/0x00007ff.run(Unknown Source)");
        assert_eq!((hidden.class.as_str(), hidden.method.as_str()), ("a.b.C$$Lambda", "run"));
        assert_eq!(Frame::parse("at home"), None);
    }

    #[test]
    fn causes_follow_the_exception_they_led_to() {
        let log = "[12:00:00] [main/INFO]: java.lang.Example: is mentioned here
java.lang.RuntimeException: Could not execute entrypoint
\tat a.A.run(A.java:1)
\tSuppressed: java.lang.IllegalStateException: closed
\t\tat z.Z.close(Z.java:1)
\tCaused by: java.lang.NoSuchMethodError: 'void y.Y.x()'
\t\t... 3 more
Caused by: org.spongepowered.asm.InjectionError: Critical injection failure
Expected 1, found 0
\tat b.B.go(B.java:2)
\t... 12 more
[12:00:01] [main/INFO]: Stopping!";
        let lines: Vec<String> = log.lines().map(str::to_string).collect();
        let trace = last_exception(&lines, None);
        let names = |chain: &[Exception]| -> Vec<(String, usize)> {
            chain.iter().map(|one| (one.name().to_string(), one.frames.len())).collect()
        };
        let main = [("RuntimeException".to_string(), 1), ("InjectionError".to_string(), 1)];
        assert_eq!(names(&trace.chain), main);
        assert_eq!(trace.chain[1].message, "Critical injection failure\nExpected 1, found 0");
        let other =
            [("IllegalStateException".to_string(), 1), ("NoSuchMethodError".to_string(), 0)];
        assert_eq!(names(&trace.others[0]), other);
        let nothing = last_exception(&["java.lang.Example: no calls".to_string()], None);
        assert_eq!(nothing, Trace::default());

        let report = "Time: now\nDescription: Ticking\n\njava.lang.Error: Boom\n\tat c.C.x(C.java:3)\n\n\nA detailed walkthrough of the error\njava.lang.Other: no\n\tat d.D.y(D.java:4)";
        let chain = last_exception(&lines, Some(report)).chain;
        assert_eq!((chain.len(), chain[0].message.as_str()), (1, "Boom"));
    }

    #[test]
    fn crashes_of_java_itself_have_a_trace_too() {
        let report = "#\n# A fatal error has been detected by the Java Runtime Environment:\n#\n#  EXCEPTION_ACCESS_VIOLATION (0xc0000005) at pc=0x00007ff9\n#\n# Problematic frame:\n# C  [nvoglv64.dll+0xe5cf89]\n#\nNative frames:\nC  [nvoglv64.dll+0xe5cf89]\n\nJava frames:\nj  org.lwjgl.opengl.GL11C.glDraw(IIIJ)V+0\nJ 123 c2 a.sodium.Draw.run()V (5 bytes) @ 0x01";
        let chain = last_exception(&[], Some(report)).chain;
        assert_eq!(chain[0].name(), "EXCEPTION_ACCESS_VIOLATION");
        assert_eq!(chain[0].message, "C  [nvoglv64.dll+0xe5cf89]");
        let classes: Vec<_> = chain[0].frames.iter().map(|frame| frame.class.as_str()).collect();
        assert_eq!(classes, ["org.lwjgl.opengl.GL11C", "a.sodium.Draw"]);
    }

    #[test]
    fn threads_that_keep_the_game_open_are_named() {
        let report = "\"DestroyJavaVM\" prio=5 Id=172 RUNNABLE\n\"Via Async 0\" prio=5 Id=99 WAITING\n\tat a.B.c(D.java:1)\n\"AWT\" daemon prio=6 Id=123 RUNNABLE\n\"text\" elsewhere";
        assert_eq!(waiting_threads(report), ["Via Async 0"]);
    }
}

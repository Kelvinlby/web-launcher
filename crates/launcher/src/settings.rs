//! The owner's settings. Those the game has too live in its own `options.txt`, where the player can change them as well.
use crate::machine::Machine;
use crate::problem::{Problem, Result};
use crate::store;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Values {
    pub heap_mb: u32,
    pub view_distance: u32,
    pub simulation_distance: u32,
    pub fps_limit: u32,
    pub width: u32,
    pub height: u32,
    pub java_args: String,
    pub microsoft_client_id: String,
}

/// What was chosen here. Everything else follows the defaults.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Chosen {
    heap_mb: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    java_args: String,
    microsoft_client_id: String,
    /// Changes that options.txt gets once the game does not run.
    view_distance: Option<u32>,
    simulation_distance: Option<u32>,
    fps_limit: Option<u32>,
}

pub struct Settings {
    file: PathBuf,
    options: PathBuf,
    chosen: Chosen,
    pub defaults: Values,
    most_heap: u32,
    offline_only: bool,
}

/// For a game that nobody sits in front of, and that starts for the first time.
const FIRST_OPTIONS: &str = "onboardAccessibility:false\npauseOnLostFocus:false\ntutorialStep:none\nenableVsync:false\ninactivityFpsLimit:\"minimized\"\n";
const VIEW: &str = "renderDistance";
const SIMULATION: &str = "simulationDistance";
const FPS: &str = "maxFps";

fn option(options: &str, name: &str) -> Option<u32> {
    options.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')?.trim().parse().ok())
}

fn with_option(options: &str, name: &str, value: u32) -> String {
    let new = format!("{name}:{value}");
    let mut found = false;
    let mut lines: Vec<&str> = options.lines().collect();
    for line in &mut lines {
        if line.split(':').next() == Some(name) {
            *line = &new;
            found = true;
        }
    }
    if !found {
        lines.push(&new);
    }
    lines.join("\n") + "\n"
}

/// Splits as a shell would, without expanding anything.
pub fn split_args(text: &str) -> Result<Vec<String>> {
    let (mut args, mut current, mut quote) = (Vec::new(), None::<String>, None);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                current.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => args.extend(current.take()),
            (q, '\\') if q != Some('\'') => current.get_or_insert_default().extend(chars.next()),
            (_, c) => current.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(Problem::bad("The Java arguments have a quote that is not closed."));
    }
    args.extend(current);
    Ok(args)
}

fn check_java_args(text: &str) -> Result<()> {
    if text.len() > 4000 {
        return Err(Problem::bad("The Java arguments are too long."));
    }
    for arg in split_args(text)? {
        if arg.starts_with("-Xmx") || arg.starts_with("-XX:MaxHeapSize") || arg.starts_with("-XX:MaxRAMPercentage") {
            return Err(Problem::bad("Set the memory with its own setting, not in the Java arguments."));
        }
        // These would start something other than the game, or need a second argument.
        let other = ["-cp", "-classpath", "--class-path", "-jar", "-m", "--module", "-p", "-version", "--version", "-showversion", "-help", "-h", "-?", "-X"];
        if !arg.starts_with('-') || arg.chars().any(char::is_control) || other.contains(&arg.as_str()) || arg.starts_with("-Dweblauncher.") || arg.starts_with("-Dfabric.addMods") {
            return Err(Problem::bad(format!("\"{arg}\" cannot be used as a Java argument here.")));
        }
    }
    Ok(())
}

fn is_client_id(id: &str) -> bool {
    id.len() == 36 && id.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

impl Settings {
    pub fn open(config: &Path, game: &Path, machine: &Machine, client_id: Option<&str>, offline_only: bool) -> io::Result<Self> {
        let client_id = client_id.map(str::trim).filter(|id| !id.is_empty());
        if offline_only && client_id.is_some() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "offline-only mode cannot be used together with a Microsoft client ID"));
        }
        if client_id.is_some_and(|id| !is_client_id(id)) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the Microsoft client ID must look like 00000000-0000-0000-0000-000000000000"));
        }
        let file = config.join("settings.json");
        let defaults = Values {
            heap_mb: machine.default_heap_mb(),
            view_distance: machine.default_view_distance(),
            simulation_distance: machine.default_simulation_distance(),
            fps_limit: 60,
            width: 1920,
            height: 1080,
            java_args: String::new(),
            microsoft_client_id: client_id.unwrap_or_default().to_owned(),
        };
        Ok(Self { chosen: store::read(&file)?, file, options: game.join("options.txt"), defaults, most_heap: machine.most_heap_mb(), offline_only })
    }

    fn options(&self) -> String {
        fs::read_to_string(&self.options).unwrap_or_default()
    }

    pub fn values(&self) -> Values {
        let (chosen, defaults, options) = (&self.chosen, &self.defaults, self.options());
        Values {
            heap_mb: chosen.heap_mb.unwrap_or(defaults.heap_mb),
            view_distance: chosen.view_distance.or_else(|| option(&options, VIEW)).unwrap_or(defaults.view_distance),
            simulation_distance: chosen.simulation_distance.or_else(|| option(&options, SIMULATION)).unwrap_or(defaults.simulation_distance),
            fps_limit: chosen.fps_limit.or_else(|| option(&options, FPS)).unwrap_or(defaults.fps_limit),
            width: chosen.width.unwrap_or(defaults.width),
            height: chosen.height.unwrap_or(defaults.height),
            java_args: chosen.java_args.clone(),
            microsoft_client_id: if self.offline_only {
                String::new()
            } else if chosen.microsoft_client_id.is_empty() {
                defaults.microsoft_client_id.clone()
            } else {
                chosen.microsoft_client_id.clone()
            },
        }
    }

    /// Tells whether what the next start would use has changed. Changes made in the game itself do not count.
    pub fn signature(&self) -> String {
        let (values, chosen) = (self.values(), &self.chosen);
        format!("{} {} {} {:?} {:?} {:?} {:?}", values.heap_mb, values.width, values.height, values.java_args, chosen.view_distance, chosen.simulation_distance, chosen.fps_limit)
    }

    pub fn view(&self) -> Value {
        json!({ "values": self.values(), "defaults": self.defaults, "limits": self.limits(), "offlineOnly": self.offline_only })
    }

    fn limits(&self) -> Value {
        json!({
            "heapMb": [1024, self.most_heap], "viewDistance": [2, 32], "simulationDistance": [5, 32], "fpsLimit": [10, 260],
            "width": [640, 3840], "height": [360, 2160],
        })
    }

    /// Takes all values or only some, alone or under "values". Only what differs is checked and kept.
    pub fn change(&mut self, body: Value) -> Result<()> {
        let Value::Object(mut body) = body else { return Err(Problem::bad("Settings must be a JSON object.")) };
        if let Some(Value::Object(inner)) = body.remove("values") {
            body = inner;
        }
        let old = self.values();
        let mut merged = serde_json::to_value(&old).expect("plain values");
        for (name, value) in body {
            match merged.get_mut(&name) {
                Some(slot) => *slot = value,
                None => return Err(Problem::bad(format!("There is no setting called \"{name}\"."))),
            }
        }
        let new: Values = serde_json::from_value(merged).map_err(|e| Problem::bad(format!("A setting has a value of the wrong kind: {e}.")))?;

        let limits = self.limits();
        let mut chosen = self.chosen.clone();
        let number = |key: &str, label: &str, old: u32, new: u32, slot: &mut Option<u32>| {
            if new == old {
                return Ok(());
            }
            let limit = |i: usize| limits[key][i].as_u64().unwrap_or(0);
            if !(limit(0)..=limit(1)).contains(&u64::from(new)) {
                return Err(Problem::bad(format!("{label} must be between {} and {}.", limit(0), limit(1))));
            }
            *slot = Some(new);
            Ok(())
        };
        number("heapMb", "Memory in MB", old.heap_mb, new.heap_mb, &mut chosen.heap_mb)?;
        number("viewDistance", "The view distance", old.view_distance, new.view_distance, &mut chosen.view_distance)?;
        number("simulationDistance", "The simulation distance", old.simulation_distance, new.simulation_distance, &mut chosen.simulation_distance)?;
        number("fpsLimit", "The frame limit", old.fps_limit, new.fps_limit, &mut chosen.fps_limit)?;
        number("width", "The width", old.width, new.width, &mut chosen.width)?;
        number("height", "The height", old.height, new.height, &mut chosen.height)?;
        if new.java_args != old.java_args {
            check_java_args(&new.java_args)?;
            chosen.java_args = new.java_args.trim().to_owned();
        }
        let id = new.microsoft_client_id.trim();
        if self.offline_only {
            if !id.is_empty() {
                return Err(Problem::forbidden("Microsoft sign-in is disabled in offline-only mode."));
            }
        } else {
            if !id.is_empty() && !is_client_id(id) {
                return Err(Problem::bad("A Microsoft client ID looks like 00000000-0000-0000-0000-000000000000. Copy the \"Application (client) ID\" from Azure."));
            }
            // The one from the command line is not kept, so that a new one there takes effect.
            chosen.microsoft_client_id = if id == self.defaults.microsoft_client_id { String::new() } else { id.to_owned() };
        }
        store::write(&self.file, &chosen)?;
        self.chosen = chosen;
        Ok(())
    }

    /// Writes what was changed here to the game's options. Only while the game does not run, as it would overwrite them.
    pub fn apply_options(&mut self) -> io::Result<()> {
        let mut options = self.options();
        let first = options.is_empty();
        let mut write = first;
        if first {
            options = FIRST_OPTIONS.to_owned();
        }
        let values = self.values();
        for (name, value, changed) in [
            (VIEW, values.view_distance, &mut self.chosen.view_distance),
            (SIMULATION, values.simulation_distance, &mut self.chosen.simulation_distance),
            (FPS, values.fps_limit, &mut self.chosen.fps_limit),
        ] {
            if changed.take().is_some() || first {
                write = true;
                options = with_option(&options, name, value);
            }
        }
        if write {
            store::write_bytes(&self.options, options.as_bytes())?;
            store::write(&self.file, &self.chosen)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    fn settings(folder: &Folder) -> Settings {
        let machine = Machine { cpu: String::new(), cores: 4, memory_bytes: 8 << 30 };
        Settings::open(&folder.0, &folder.0, &machine, None, false).unwrap()
    }

    #[test]
    fn keeps_what_the_player_changes_in_the_game() {
        let folder = Folder::new();
        let mut settings = settings(&folder);
        settings.apply_options().unwrap();
        let file = folder.0.join("options.txt");
        let first = fs::read_to_string(&file).unwrap();
        assert!(first.contains("renderDistance:12\n") && first.contains("maxFps:60\n") && first.contains("tutorialStep:none\n"));

        settings.change(json!({"values": {"viewDistance": 16}})).unwrap();
        fs::write(&file, "version:1\nrenderDistance:9\nmaxFps:120\nkey_key.jump:key.keyboard.space\n").unwrap();
        assert_eq!((settings.values().view_distance, settings.values().fps_limit), (16, 120));
        settings.apply_options().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "version:1\nrenderDistance:16\nmaxFps:120\nkey_key.jump:key.keyboard.space\n");

        fs::write(&file, "renderDistance:7\n").unwrap();
        settings.apply_options().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "renderDistance:7\n", "an applied change is not applied again");
    }

    #[test]
    fn refuses_bad_values() {
        let folder = Folder::new();
        let mut settings = settings(&folder);
        for bad in [json!({"heapMb": 512}), json!({"heapMb": 9999999}), json!({"fpsLimit": "x"}), json!({"nonsense": 1}), json!([]), json!({"javaArgs": "-Xmx9G"}), json!({"javaArgs": "Main"}), json!({"javaArgs": "'-Da"}), json!({"microsoftClientId": "abc"})] {
            assert!(settings.change(bad.clone()).is_err(), "{bad}");
        }
        settings.change(json!({"heapMb": 3072, "javaArgs": "-Da=\"b c\" -XX:+UseZGC"})).unwrap();
        let again = super::Settings::open(&folder.0, &folder.0, &Machine { cpu: String::new(), cores: 4, memory_bytes: 8 << 30 }, None, false).unwrap();
        assert_eq!(again.values().heap_mb, 3072);
        assert_eq!(split_args(&again.values().java_args).unwrap(), ["-Da=b c", "-XX:+UseZGC"]);
    }

    #[test]
    fn a_preset_client_id_counts_until_another_is_set() {
        let folder = crate::testing::Folder::new();
        let machine = Machine { cpu: String::new(), cores: 4, memory_bytes: 8 << 30 };
        let (group, own) = ("11111111-2222-3333-4444-555555555555", "99999999-2222-3333-4444-555555555555");
        let open = |id| Settings::open(&folder.0, &folder.0, &machine, id, false);
        let mut settings = open(Some(group)).unwrap();
        assert_eq!(settings.values().microsoft_client_id, group);
        settings.change(json!({"heapMb": 2048, "microsoftClientId": group})).unwrap();
        assert_eq!(open(Some(own)).unwrap().values().microsoft_client_id, own);
        settings.change(json!({"microsoftClientId": own})).unwrap();
        assert_eq!(open(Some(group)).unwrap().values().microsoft_client_id, own);
        settings.change(json!({"microsoftClientId": ""})).unwrap();
        assert_eq!(settings.values().microsoft_client_id, group);
        assert!(open(Some("nonsense")).is_err());
    }

    #[test]
    fn offline_only_hides_and_forbids_client_id() {
        let folder = crate::testing::Folder::new();
        let machine = Machine { cpu: String::new(), cores: 4, memory_bytes: 8 << 30 };
        let saved = "11111111-2222-3333-4444-555555555555";
        assert!(Settings::open(&folder.0, &folder.0, &machine, Some(saved), true).is_err());

        let mut normal = Settings::open(&folder.0, &folder.0, &machine, None, false).unwrap();
        normal.change(json!({"microsoftClientId": saved})).unwrap();

        let mut offline = Settings::open(&folder.0, &folder.0, &machine, None, true).unwrap();
        assert_eq!(offline.values().microsoft_client_id, "");
        assert_eq!(offline.view()["offlineOnly"], true);
        assert_eq!(offline.change(json!({"microsoftClientId": saved})).unwrap_err().status, axum::http::StatusCode::FORBIDDEN);
        // Updating other settings works and keeps any earlier saved client ID intact for normal mode.
        offline.change(json!({"heapMb": 3072, "microsoftClientId": ""})).unwrap();
        let back = Settings::open(&folder.0, &folder.0, &machine, None, false).unwrap();
        assert_eq!((back.values().heap_mb, back.values().microsoft_client_id.as_str()), (3072, saved));
    }
}

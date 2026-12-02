use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml::Spanned;

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("{}: does not exist", path.display())]
    Missing { path: PathBuf },
    #[error("could not read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{}:{line}: {message}", path.display())]
    Invalid {
        path: PathBuf,
        line: usize,
        message: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default)]
    pub notify: Notify,
    #[serde(default, rename = "launcher")]
    pub launchers: Vec<Launcher>,
    #[serde(default)]
    pub monitors: Monitors,
    #[serde(default)]
    pub session: Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Notify {
    pub app: String,
    pub game_unit: String,
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            app: "FeatheryOne".into(),
            game_unit: "gsr-replay.service".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Monitors {
    pub main: String,

    pub top: String,
}

impl Default for Monitors {
    fn default() -> Self {
        Self {
            main: "LC24RG50".into(),
            top: "SAMSUNG".into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Session {
    pub tf2_focus_guard: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launcher {
    name: Spanned<String>,

    #[serde(default)]
    pub exec: Option<PathBuf>,

    #[serde(default)]
    pub exec_from_args: bool,

    #[serde(default)]
    pub via: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,

    #[serde(default)]
    pub env_default: BTreeMap<String, String>,

    #[serde(default)]
    pub env_append: BTreeMap<String, String>,
    #[serde(default)]
    pub unset: Vec<String>,

    #[serde(default)]
    pub inhibit_idle: Option<String>,

    #[serde(default = "default_inhibit_reason")]
    pub inhibit_reason: String,

    #[serde(default)]
    pub detach: bool,

    #[serde(default)]
    pub if_missing: Option<String>,

    #[serde(default)]
    pub no_new_privs: Option<OwnUnit>,

    #[serde(default)]
    pub start_first: Option<StartFirst>,

    #[serde(default, rename = "route")]
    pub routes: Vec<Route>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnUnit {
    pub unit: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartFirst {
    pub args_prefix: String,

    pub pidfile: PathBuf,

    pub ready: String,

    pub timeout: u64,

    pub settle: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub to: String,
    pub hosts: Vec<String>,

    #[serde(default)]
    pub keep_if: Vec<String>,
    #[serde(default)]
    pub vars: BTreeMap<String, VarRule>,
    #[serde(rename = "path")]
    pub paths: Vec<RoutePath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutePath {
    #[serde(rename = "match")]
    pub pattern: String,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VarRule {
    pub chars: String,
    pub max: usize,
}

impl VarRule {
    fn accepts(&self, value: &str) -> bool {
        let set: Vec<char> = self.chars.chars().collect();
        let ok = |c: char| {
            let mut i = 0;
            while i < set.len() {
                if i + 2 < set.len() && set[i + 1] == '-' {
                    if (set[i]..=set[i + 2]).contains(&c) {
                        return true;
                    }
                    i += 3;
                } else {
                    if set[i] == c {
                        return true;
                    }
                    i += 1;
                }
            }
            false
        };
        (1..=self.max).contains(&value.chars().count()) && value.chars().all(ok)
    }
}

impl Route {
    fn matches(&self, url: &str) -> Option<Vec<String>> {
        let rest = self.hosts.iter().find_map(|host| {
            ["http://", "https://"]
                .iter()
                .find_map(|scheme| url.strip_prefix(scheme)?.strip_prefix(host.as_str()))
        })?;
        if self.keep_if.iter().any(|k| rest.contains(k.as_str())) {
            return None;
        }
        let path = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
        for p in &self.paths {
            if let Some((prefix, var)) =
                p.pattern.strip_suffix('}').and_then(|s| s.rsplit_once('{'))
            {
                let Some(value) = path.strip_prefix(prefix) else {
                    continue;
                };
                let value = value.strip_suffix('/').unwrap_or(value);
                let rule = self.vars.get(var)?;
                if !rule.accepts(value) {
                    return None;
                }
                let placeholder = format!("{{{var}}}");
                return Some(
                    p.args
                        .iter()
                        .map(|a| a.replace(&placeholder, value))
                        .collect(),
                );
            }
            let same = path == p.pattern || (p.pattern == "/" && path.is_empty());
            if same {
                return Some(p.args.clone());
            }
        }
        None
    }
}

fn default_inhibit_reason() -> String {
    "in use".into()
}

impl Launcher {
    pub fn name(&self) -> &str {
        self.name.get_ref()
    }

    pub fn route(&self, args: &[String]) -> Option<(&str, Vec<String>)> {
        let mut plain = args.iter().filter(|a| !a.starts_with('-'));
        let url = plain.next()?;
        if plain.next().is_some() {
            return None;
        }
        self.routes
            .iter()
            .find_map(|r| r.matches(url).map(|a| (r.to.as_str(), a)))
    }
}

pub fn load(path: &Path) -> Result<Manifest, ManifestError> {
    let text = fs::read_to_string(path).map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => ManifestError::Missing { path: path.into() },
        _ => ManifestError::Read {
            path: path.into(),
            source,
        },
    })?;
    parse(path, &text)
}

pub fn parse(path: &Path, text: &str) -> Result<Manifest, ManifestError> {
    let invalid = |span: Option<Range<usize>>, message: String| ManifestError::Invalid {
        path: path.into(),
        line: line_at(text, span.map_or(0, |s| s.start)),
        message,
    };
    let manifest: Manifest =
        toml::from_str(text).map_err(|e| invalid(e.span(), e.message().to_owned()))?;
    let names: BTreeSet<&str> = manifest.launchers.iter().map(Launcher::name).collect();
    let mut seen = BTreeSet::new();
    for launcher in &manifest.launchers {
        let span = Some(launcher.name.span());
        let name = launcher.name();
        let refuse =
            |why: String| Err(invalid(span.clone(), format!("launcher \"{name}\": {why}")));
        if name.is_empty() {
            return Err(invalid(span, "launcher without a name".into()));
        }
        let ways = [
            launcher.exec.is_some(),
            launcher.exec_from_args,
            launcher.via.is_some(),
        ];
        if ways.iter().filter(|w| **w).count() != 1 {
            return refuse("use exactly one of exec, exec_from_args or via".into());
        }
        if launcher.detach && launcher.inhibit_idle.is_some() {
            return refuse(
                "detach does not wait for the app, so it cannot hold inhibit_idle".into(),
            );
        }
        let targets = launcher
            .via
            .iter()
            .chain(launcher.routes.iter().map(|r| &r.to));
        for target in targets {
            if !names.contains(target.as_str()) || target == name {
                return refuse(format!(
                    "points to \"{target}\", which is not another launcher"
                ));
            }
        }
        if !seen.insert(name) {
            return Err(invalid(span, format!("launcher \"{name}\" is repeated")));
        }
    }
    Ok(manifest)
}

fn line_at(text: &str, offset: usize) -> usize {
    let end = offset.min(text.len());
    text.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

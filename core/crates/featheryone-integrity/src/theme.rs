//! The registry of theme generators: each module owns its own logic (`glass-dusk` belongs to
//! `palette`), and the rule calls it by name. Without a registered generator the rule stays
//! declared and shadow mode compares trigger and outputs; the outputs themselves are the
//! generator's contract (content parity is covered by the `palette` test bench).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use featheryone::launch_env::expand;
use featheryone::manifest::ThemeRule;

use crate::rule::IntegrityError;

/// A theme generator: regenerates the outputs from the theme and checks what it produced;
/// the `Err` is the reason, as text, for the notification.
pub type Generator = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;

/// The generators the modules registered, by the name the manifest uses.
#[derive(Default)]
pub struct Generators(BTreeMap<String, Generator>);

impl Generators {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn register<F>(&mut self, name: &str, generator: F)
    where
        F: Fn(&Path) -> Result<(), String> + Send + Sync + 'static,
    {
        self.0.insert(name.to_owned(), Arc::new(generator));
    }

    fn get(&self, name: &str) -> Option<&Generator> {
        self.0.get(name)
    }
}

/// What happened when running the rule's generator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Regenerated {
    /// Ran and verified the outputs.
    Ran,
    /// No generator with that name (`palette` has not registered yet): nothing done, no error.
    MissingGenerator,
}

/// Runs the rule's generator on its theme.
pub fn regenerate(
    rule: &ThemeRule,
    generators: &Generators,
    home: &Path,
) -> Result<Regenerated, IntegrityError> {
    let Some(generator) = generators.get(&rule.generator) else {
        return Ok(Regenerated::MissingGenerator);
    };
    let theme = expand(&rule.theme, home);
    generator(&theme).map_err(|why| IntegrityError::Failed {
        what: format!("generator {} failed: {why}", rule.generator),
    })?;
    Ok(Regenerated::Ran)
}

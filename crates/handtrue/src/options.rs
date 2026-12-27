//! What HandTrue does beyond recording, and what the user turned off.
//!
//! `~/.handtrue/options.json` is written by `handtrue enable` and `handtrue set`. Until
//! it exists nothing in [`Feature`] runs: a machine whose binary was upgraded
//! under an older `handtrue enable` keeps the behaviour its user agreed to
//! (DECISIONS D163).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Something that can be turned off on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    CoAuthor,
    EvidenceLine,
    HeldMessage,
    StateFile,
    PlanSuggestion,
}

impl Feature {
    pub const ALL: &'static [Feature] = &[
        Feature::CoAuthor,
        Feature::EvidenceLine,
        Feature::HeldMessage,
        Feature::StateFile,
        Feature::PlanSuggestion,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Feature::CoAuthor => "coauthor",
            Feature::EvidenceLine => "evidence-line",
            Feature::HeldMessage => "held-message",
            Feature::StateFile => "state-file",
            Feature::PlanSuggestion => "plan-suggestion",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Feature::CoAuthor => "keep AI co-author lines out of the agent's commits",
            Feature::EvidenceLine => "one line after the agent codes: what was checked",
            Feature::HeldMessage => "hold the first message into a large, cold session once",
            Feature::StateFile => "keep .handtrue/STATE.md in each Git repository, never committed",
            Feature::PlanSuggestion => "ask the agent to keep a short task list for larger work",
        }
    }

    pub fn parse(s: &str) -> Option<Feature> {
        Feature::ALL.iter().copied().find(|f| f.name() == s)
    }
}

/// What is off in one project.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectOptions {
    pub root: String,
    pub off: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub off: Vec<String>,
    /// By workspace id.
    pub projects: BTreeMap<String, ProjectOptions>,
}

pub fn path(home: &Path) -> PathBuf {
    home.join("options.json")
}

impl Options {
    /// `None` when `handtrue enable` has not offered these features, and when the
    /// file cannot be read: a choice that cannot be read is not guessed.
    pub fn load(home: &Path) -> Option<Options> {
        let text = std::fs::read_to_string(path(home)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, home: &Path) -> std::io::Result<()> {
        crate::home::ensure_home(home)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::atomic::write(&path(home), text.as_bytes())
    }

    pub fn on(&self, feature: Feature, project_id: &str) -> bool {
        let named = |list: &[String]| list.iter().any(|f| f == feature.name());
        !named(&self.off) && !self.projects.get(project_id).is_some_and(|p| named(&p.off))
    }

    /// Turns a feature on or off, everywhere or in one project (`(id, root)`).
    /// Turning it on everywhere leaves the projects it is off in alone.
    pub fn set(&mut self, feature: Feature, on: bool, project: Option<(&str, &str)>) {
        let list = match project {
            None => &mut self.off,
            Some((id, root)) => {
                let p = self.projects.entry(id.to_string()).or_default();
                p.root = root.to_string();
                &mut p.off
            }
        };
        list.retain(|f| f != feature.name());
        if !on {
            list.push(feature.name().to_string());
        }
        self.projects.retain(|_, p| !p.off.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_everywhere_or_in_one_project() {
        let d = tempfile::tempdir().unwrap();
        assert!(Options::load(d.path()).is_none());
        let mut o = Options::default();
        o.set(Feature::CoAuthor, false, Some(("p1", "/a")));
        o.set(Feature::HeldMessage, false, None);
        o.save(d.path()).unwrap();
        let o = Options::load(d.path()).unwrap();
        assert!(!o.on(Feature::CoAuthor, "p1") && o.on(Feature::CoAuthor, "p2"));
        assert!(!o.on(Feature::HeldMessage, "p2"));
        let mut o = o;
        o.set(Feature::CoAuthor, true, Some(("p1", "/a")));
        assert!(o.on(Feature::CoAuthor, "p1") && o.projects.is_empty());
        std::fs::write(path(d.path()), "{").unwrap();
        assert!(Options::load(d.path()).is_none());
        for f in Feature::ALL {
            assert_eq!(Feature::parse(f.name()), Some(*f));
        }
    }
}

//! Keep a pinned image and its worker name on the same version.
use serde::Deserialize;

// Plans already in service retain their pinned release until the operator migrates them.
#[derive(Clone, Copy, Default, Deserialize)]
pub enum Release {
    #[default]
    #[serde(rename = "2026.12.13-tcp")]
    Original,
    #[serde(rename = "2026.12.13-tcp-r1")]
    RevisionOne,
    #[serde(rename = "2026.12.14-tcp")]
    SourceBinding,
}
impl Release {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Original => "2026.12.13-tcp",
            Self::RevisionOne => "2026.12.13-tcp-r1",
            Self::SourceBinding => "2026.12.14-tcp",
        }
    }
}

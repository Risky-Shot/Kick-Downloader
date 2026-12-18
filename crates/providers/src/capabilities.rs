use serde::{Deserialize, Serialize};

use kickdl_core::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ChannelLookup,
    VodListing,
    ClipListing,
    MediaResolution,
    DirectHlsPlaylist,
    DirectMp4,
    LocalImport,
    ChannelDownload,
}

impl Capability {
    pub fn as_str(&self) -> &'static str {
        match self {
            Capability::ChannelLookup => "channel_lookup",
            Capability::VodListing => "vod_listing",
            Capability::ClipListing => "clip_listing",
            Capability::MediaResolution => "media_resolution",
            Capability::DirectHlsPlaylist => "direct_hls_playlist",
            Capability::DirectMp4 => "direct_mp4",
            Capability::LocalImport => "local_import",
            Capability::ChannelDownload => "channel_download",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Capabilities {
    entries: std::collections::BTreeMap<String, CapabilityState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityState {
    pub supported: bool,
    pub reason: Option<String>,
    pub recovery: Option<String>,
}

impl Capabilities {
    pub fn set_supported(&mut self, capability: Capability) {
        self.entries.insert(
            capability.as_str().to_string(),
            CapabilityState {
                supported: true,
                reason: None,
                recovery: None,
            },
        );
    }

    pub fn set_unsupported(
        &mut self,
        capability: Capability,
        reason: impl Into<String>,
        recovery: impl Into<String>,
    ) {
        self.entries.insert(
            capability.as_str().to_string(),
            CapabilityState {
                supported: false,
                reason: Some(reason.into()),
                recovery: Some(recovery.into()),
            },
        );
    }

    pub fn is_supported(&self, capability: Capability) -> bool {
        self.entries
            .get(capability.as_str())
            .map(|s| s.supported)
            .unwrap_or(false)
    }

    pub fn require(&self, capability: Capability) -> Result<()> {
        match self.entries.get(capability.as_str()) {
            Some(state) if state.supported => Ok(()),
            Some(state) => Err(AppError::capability_unsupported(
                capability.as_str(),
                state
                    .recovery
                    .clone()
                    .unwrap_or_else(|| "Use a supported source.".to_string()),
            )),
            None => Err(AppError::capability_unsupported(
                capability.as_str(),
                "Use a supported source or import a local file.",
            )),
        }
    }

    pub fn entries(&self) -> &std::collections::BTreeMap<String, CapabilityState> {
        &self.entries
    }
}

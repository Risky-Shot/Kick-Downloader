//! Credential-free fixture provider for local tests and demos.

use async_trait::async_trait;
use kickdl_core::{AppError, Result};

use crate::capabilities::{Capabilities, Capability};
use crate::classify::{classify_source, ResolvedSource, SourceInput};
use crate::Provider;

#[derive(Debug, Clone)]
pub struct FixtureProvider {
    pub base_url: String,
    pub allow_loopback_http: bool,
}

impl FixtureProvider {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            allow_loopback_http: true,
        }
    }

    /// Resolve local fixture source ids or classify a normal source input.
    pub fn resolve(&self, input: &str) -> Result<ResolvedSource> {
        match input {
            "fixture-vod-4h" => Ok(ResolvedSource::HlsPlaylist {
                url: format!("{}/vod.m3u8", self.base_url),
            }),
            other => match classify_source(other)? {
                SourceInput::HlsPlaylist { url } => Ok(ResolvedSource::HlsPlaylist { url }),
                SourceInput::DirectMp4 { url } => Ok(ResolvedSource::DirectMp4 { url }),
                SourceInput::LocalFile { path } => Ok(ResolvedSource::LocalFile { path }),
                SourceInput::Channel { slug, url, .. } => Ok(ResolvedSource::Channel {
                    channel: crate::classify::ChannelRef {
                        provider: "fixture".to_string(),
                        slug,
                        url,
                    },
                }),
                SourceInput::VodPage { url, .. } => Ok(ResolvedSource::UnsupportedPage {
                    provider: "fixture".to_string(),
                    media_type: crate::classify::KickMediaKind::Vod,
                    page_url: url,
                    recovery:
                        "Fixture pages are not live media. Use fixture-vod-4h or a local export."
                            .to_string(),
                }),
                SourceInput::ClipPage { url, .. } => Ok(ResolvedSource::UnsupportedPage {
                    provider: "fixture".to_string(),
                    media_type: crate::classify::KickMediaKind::Clip,
                    page_url: url,
                    recovery:
                        "Fixture pages are not live media. Use fixture-vod-4h or a local export."
                            .to_string(),
                }),
            },
        }
    }
}

#[async_trait]
impl Provider for FixtureProvider {
    fn name(&self) -> &'static str {
        "fixture"
    }

    fn capabilities(&self) -> Capabilities {
        let mut caps = Capabilities::default();
        caps.set_unsupported(
            Capability::ChannelLookup,
            "fixture channels are not live Kick channels",
            "Use the fixture-vod-4h source id with the local fixture server.",
        );
        caps.set_unsupported(
            Capability::VodListing,
            "fixture provider does not provide listings",
            "Use the fixture-vod-4h source id.",
        );
        caps.set_unsupported(
            Capability::ClipListing,
            "fixture provider does not provide listings",
            "Use the fixture-vod-4h source id.",
        );
        caps.set_supported(Capability::MediaResolution);
        caps.set_supported(Capability::DirectHlsPlaylist);
        caps.set_supported(Capability::DirectMp4);
        caps.set_supported(Capability::LocalImport);
        caps.set_unsupported(
            Capability::ChannelDownload,
            "fixture provider does not download channels",
            "Use the fixture-vod-4h source id.",
        );
        caps
    }

    async fn resolve_source(&self, input: &str) -> Result<ResolvedSource> {
        self.resolve(input)
    }

    async fn resolve_media(&self, source_ref: &str) -> Result<ResolvedSource> {
        if source_ref == "fixture-vod-4h" {
            self.resolve(source_ref)
        } else {
            Err(AppError::needs_input(
                "unknown fixture source reference",
                "Use fixture-vod-4h with the local fixture server running.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_fixture_id_and_rejects_live_pages() {
        let provider = FixtureProvider::new("http://127.0.0.1:8787");
        let resolved = provider.resolve("fixture-vod-4h").unwrap();
        assert_eq!(
            resolved,
            ResolvedSource::HlsPlaylist {
                url: "http://127.0.0.1:8787/vod.m3u8".to_string()
            }
        );
        let page = provider
            .resolve("https://kick.com/example/videos/abc")
            .unwrap();
        assert!(matches!(page, ResolvedSource::UnsupportedPage { .. }));
    }
}

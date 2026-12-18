//! Provider boundary: source classification, capabilities, Kick channel
//! lookup and a credential-free fixture provider.

pub mod capabilities;
pub mod classify;
pub mod fixture;
pub mod kick;
pub mod url_guard;

pub use capabilities::{Capabilities, Capability};
pub use classify::{
    classify_source, ChannelRef, KickMediaKind, KickVodMetadata, ResolvedSource, SourceInput,
};
pub use fixture::FixtureProvider;
pub use kick::{ChannelMetadata, KickProvider, KickProviderConfig, KickVodResolution};
pub use url_guard::validate_remote_url;

use kickdl_core::Result;

#[derive(Debug, Clone)]
pub struct VodItem {
    pub id: String,
    pub title: String,
    pub duration_us: Option<u64>,
    pub published_at: Option<String>,
    pub thumbnail_url: Option<String>,
    pub available: bool,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ClipItem {
    pub id: String,
    pub title: String,
    pub duration_us: Option<u64>,
    pub published_at: Option<String>,
    pub thumbnail_url: Option<String>,
    pub available: bool,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ListPage<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

/// Provider operations are exposed independently so unsupported capabilities
/// stay visibly unavailable.
#[async_trait::async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &'static str;
    fn capabilities(&self) -> Capabilities;

    /// Classify and resolve a source input (channel, page, media URL or local
    /// file). Does not fetch media.
    async fn resolve_source(&self, input: &str) -> Result<ResolvedSource>;

    async fn lookup_channel(&self, _slug: &str) -> Result<ChannelMetadata> {
        Err(kickdl_core::AppError::capability_unsupported(
            "channel lookup",
            "Configure KICK_ACCESS_TOKEN or use a local file or HLS URL.",
        ))
    }

    async fn list_vods(&self, _channel: &str, _cursor: Option<&str>) -> Result<ListPage<VodItem>> {
        Err(kickdl_core::AppError::capability_unsupported(
            "VOD listing",
            "Use the Creator Dashboard VODs page and import the downloaded file.",
        ))
    }

    async fn list_clips(
        &self,
        _channel: &str,
        _cursor: Option<&str>,
    ) -> Result<ListPage<ClipItem>> {
        Err(kickdl_core::AppError::capability_unsupported(
            "clip listing",
            "Use the native clip download action on Kick and import the file.",
        ))
    }

    /// Resolve media just before a job starts. A metadata token does not give
    /// download rights.
    async fn resolve_media(&self, _source_ref: &str) -> Result<ResolvedSource> {
        Err(kickdl_core::AppError::capability_unsupported(
            "media resolution",
            "Import a downloaded file or use an authorized completed HLS playlist.",
        ))
    }
}

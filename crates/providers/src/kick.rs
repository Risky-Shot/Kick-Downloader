//! Kick provider integration.
//!
//! Verified capabilities:
//! - Channel lookup via `GET https://api.kick.com/public/v1/channels?slug={slug}`
//!   with a bearer token.
//! - Public VOD page resolution via Kick's public web endpoints:
//!   `POST https://web.kick.com/api/v1/stream/{id}/playback` for the creator id,
//!   then `GET https://web.kick.com/api/v1/channels/{channel_id}/videos/{id}`
//!   for the recording HLS URL and metadata.
//!
//! Public VOD pages need no login. Private and subscriber-only VODs are not
//! supported. VOD listing, clip listing and channel download remain typed
//! capability errors.

use std::time::Duration;

use async_trait::async_trait;
use kickdl_core::{redact_url, AppError, ErrorKind, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::capabilities::{Capabilities, Capability};
use crate::classify::{
    classify_source, ChannelRef, KickMediaKind, KickVodMetadata, ResolvedSource, SourceInput,
};
use crate::url_guard::validate_remote_url;
use crate::Provider;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelMetadata {
    pub provider: String,
    pub id: String,
    pub slug: String,
    pub name: String,
    pub page_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub followers: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    pub is_live: Option<bool>,
    pub verified_via: String,
}

/// Resolved public Kick VOD page: the HLS recording URL and public metadata.
#[derive(Debug, Clone)]
pub struct KickVodResolution {
    pub media_url: String,
    pub metadata: KickVodMetadata,
}

/// Configuration for the Kick provider. Tokens stay in memory and are never
/// persisted or logged.
#[derive(Debug, Clone)]
pub struct KickProviderConfig {
    pub api_base: String,
    /// Public Kick web API base used by the VOD player.
    pub web_api_base: String,
    pub access_token: Option<String>,
    /// Optional credential broker URL. The broker response must contain
    /// `access_token`. Disabled when empty.
    pub credential_broker: Option<String>,
    pub allow_loopback_http: bool,
}

impl Default for KickProviderConfig {
    fn default() -> Self {
        Self {
            api_base: "https://api.kick.com/public/v1".to_string(),
            web_api_base: "https://web.kick.com/api/v1".to_string(),
            access_token: std::env::var("KICK_ACCESS_TOKEN")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            credential_broker: std::env::var("KICK_CREDENTIAL_BROKER")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            allow_loopback_http: false,
        }
    }
}

pub struct KickProvider {
    config: KickProviderConfig,
    client: reqwest::Client,
    fallback_client: reqwest::Client,
}

fn build_http_client(native_tls: bool) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .user_agent("kickdl/0.1");
    #[cfg(windows)]
    {
        builder = if native_tls {
            builder.use_native_tls()
        } else {
            builder.use_rustls_tls()
        };
    }
    #[cfg(not(windows))]
    let _ = native_tls;
    builder
        .build()
        .map_err(|e| AppError::network(format!("failed to build HTTP client: {e}")))
}

impl KickProvider {
    pub fn new(config: KickProviderConfig) -> Result<Self> {
        #[cfg(windows)]
        let (client, fallback_client) = (build_http_client(true)?, build_http_client(false)?);
        #[cfg(not(windows))]
        let (client, fallback_client) = (build_http_client(false)?, build_http_client(false)?);
        Ok(Self::with_clients(config, client, fallback_client))
    }

    fn with_clients(
        config: KickProviderConfig,
        client: reqwest::Client,
        fallback_client: reqwest::Client,
    ) -> Self {
        Self {
            config,
            client,
            fallback_client,
        }
    }

    pub fn config(&self) -> &KickProviderConfig {
        &self.config
    }

    async fn bearer_token(&self) -> Result<String> {
        if let Some(token) = &self.config.access_token {
            return Ok(token.clone());
        }
        if let Some(broker) = &self.config.credential_broker {
            validate_remote_url(broker, self.config.allow_loopback_http)?;
            let response = self.client.get(broker).send().await.map_err(|e| {
                AppError::network(format!(
                    "credential broker request failed: {}",
                    redact_error(&e)
                ))
            })?;
            if !response.status().is_success() {
                return Err(AppError::http_status(
                    response.status().as_u16(),
                    "credential broker",
                ));
            }
            #[derive(Deserialize)]
            struct BrokerResponse {
                access_token: String,
            }
            let body: BrokerResponse = response.json().await.map_err(|_| {
                AppError::needs_input(
                    "credential broker did not return an access token",
                    "Set KICK_ACCESS_TOKEN for this session.",
                )
            })?;
            if body.access_token.trim().is_empty() {
                return Err(AppError::needs_input(
                    "credential broker returned an empty token",
                    "Set KICK_ACCESS_TOKEN for this session.",
                ));
            }
            return Ok(body.access_token);
        }
        Err(AppError::needs_input(
            "Kick channel lookup needs a bearer token",
            "Set KICK_ACCESS_TOKEN (with channel read scope) or configure a credential broker, then retry.",
        ))
    }

    pub fn capabilities_for_config(config: &KickProviderConfig) -> Capabilities {
        let mut caps = Capabilities::default();
        if config.access_token.is_some() || config.credential_broker.is_some() {
            caps.set_supported(Capability::ChannelLookup);
        } else {
            caps.set_unsupported(
                Capability::ChannelLookup,
                "no Kick bearer token is configured",
                "Set KICK_ACCESS_TOKEN or configure a credential broker, then inspect the channel again.",
            );
        }
        caps.set_unsupported(
            Capability::VodListing,
            "channel archive enumeration is not a verified public Kick API feature",
            "Open a public VOD page link in Source, or open https://dashboard.kick.com/studio/vods for your own VODs and import the local file.",
        );
        caps.set_unsupported(
            Capability::ClipListing,
            "clip listing is not a verified public Kick API feature",
            "Use the native clip download action on Kick, then import the local file.",
        );
        caps.set_supported(Capability::MediaResolution);
        caps.set_unsupported(
            Capability::ChannelDownload,
            "automated channel browsing and download are not supported until official access is verified end to end",
            "Open a public VOD page link in Source, or download your own VOD from https://dashboard.kick.com/studio/vods and import it.",
        );
        caps.set_supported(Capability::DirectHlsPlaylist);
        caps.set_supported(Capability::DirectMp4);
        caps.set_supported(Capability::LocalImport);
        caps
    }

    pub async fn lookup_channel_impl(&self, slug: &str) -> Result<ChannelMetadata> {
        let slug = slug.trim().trim_start_matches('@');
        if slug.is_empty()
            || !slug
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(AppError::invalid_request(
                "channel slug contains unsupported characters",
            ));
        }
        self.capabilities().require(Capability::ChannelLookup)?;
        let token = self.bearer_token().await?;
        let base = self.config.api_base.trim_end_matches('/');
        let url = format!("{base}/channels?slug={slug}");
        validate_remote_url(&url, self.config.allow_loopback_http)?;

        let response = self
            .client
            .get(&url)
            .bearer_auth(&token)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| {
                AppError::network(format!("channel lookup failed: {}", redact_error(&e)))
            })?;
        let status = response.status();
        if !status.is_success() {
            let err = AppError::http_status(status.as_u16(), "Kick channel lookup");
            return Err(err);
        }
        let body: serde_json::Value = response.json().await.map_err(|_| {
            AppError::network("Kick channel lookup returned an unreadable response")
        })?;
        let data = body
            .get("data")
            .and_then(|d| d.as_array())
            .cloned()
            .unwrap_or_default();
        let entry = data.first().ok_or_else(|| {
            AppError::new(
                kickdl_core::ErrorKind::NeedsInput,
                "channel_not_found",
                format!("no Kick channel found with slug '{slug}'"),
                "Check the channel slug and retry.",
            )
        })?;
        let id = entry
            .get("broadcaster_user_id")
            .or_else(|| entry.get("id"))
            .map(|v| match v {
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::String(s) => s.clone(),
                _ => String::new(),
            })
            .unwrap_or_default();
        if id.is_empty() {
            return Err(AppError::network(
                "Kick channel lookup response did not contain a channel id",
            ));
        }
        let returned_slug = entry
            .get("slug")
            .and_then(|v| v.as_str())
            .unwrap_or(slug)
            .to_string();
        let name = entry
            .get("channel_description")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| returned_slug.clone());
        let followers = entry
            .get("followers_count")
            .or_else(|| entry.get("followers"))
            .and_then(|v| v.as_u64());
        let thumbnail = entry
            .get("profile_picture")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let is_live = entry
            .get("stream")
            .and_then(|s| s.get("is_live"))
            .and_then(|v| v.as_bool());
        Ok(ChannelMetadata {
            provider: "kick".to_string(),
            id,
            slug: returned_slug.clone(),
            name,
            page_url: format!("https://kick.com/{returned_slug}"),
            followers,
            thumbnail_url: thumbnail,
            is_live,
            verified_via: "official_api".to_string(),
        })
    }

    /// Resolve a public Kick VOD page to its HLS recording URL and metadata.
    ///
    /// `channel` is the slug from `/{channel}/videos/{id}`. It may be empty for
    /// legacy `/video/{id}` links; those use the playback endpoint to find the
    /// creator id.
    pub async fn resolve_vod_page(
        &self,
        channel: &str,
        id: &str,
        page_url: &str,
    ) -> Result<KickVodResolution> {
        let id = id.trim();
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(AppError::invalid_request(
                "Kick VOD id contains unsupported characters",
            ));
        }
        let channel = channel.trim().trim_start_matches('@');
        if !channel.is_empty()
            && !channel
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(AppError::invalid_request(
                "Kick channel slug contains unsupported characters",
            ));
        }
        validate_remote_url(page_url, self.config.allow_loopback_http)?;

        // The public playback endpoint returns the creator id and a VOD
        // manifest URL. Use the creator id to read the VOD metadata, which
        // includes the clean recording HLS URL. This works for both
        // /{channel}/videos/{id} and legacy /video/{id} links.
        let (status, playback) = self.fetch_playback(id).await?;
        if status == 404 || status == 410 {
            return Err(vod_not_found(id));
        }
        if status == 401 || status == 403 {
            return Err(kick_request_blocked(status));
        }
        if !(200..300).contains(&status) {
            return Err(AppError::http_status(status, "Kick VOD playback"));
        }
        if let Some(creator_id) = playback
            .get("video_session")
            .and_then(|s| s.get("creator_id"))
            .and_then(json_id)
        {
            match self.fetch_vod_detail(&creator_id, id).await {
                Ok((detail_status, detail)) if (200..300).contains(&detail_status) => {
                    return parse_vod_response(
                        detail_status,
                        &detail,
                        channel,
                        id,
                        page_url,
                        self.config.allow_loopback_http,
                    );
                }
                Ok((detail_status, _)) if detail_status == 401 || detail_status == 403 => {
                    return Err(kick_request_blocked(detail_status));
                }
                _ => {}
            }
        }
        parse_playback_fallback(
            &playback,
            channel,
            id,
            page_url,
            self.config.allow_loopback_http,
        )
    }

    async fn fetch_vod_detail(&self, channel_id: &str, id: &str) -> Result<(u16, Value)> {
        let base = self.config.web_api_base.trim_end_matches('/');
        let url = format!("{base}/channels/{channel_id}/videos/{id}");
        self.get_json_response(&url, "Kick VOD metadata").await
    }

    async fn fetch_playback(&self, id: &str) -> Result<(u16, Value)> {
        let base = self.config.web_api_base.trim_end_matches('/');
        let url = format!("{base}/stream/{id}/playback");
        let body = json!({
            "video_player": {"player": {}},
            "video_session": {},
            "user_session": {"non_personalised_ads": true}
        });
        self.post_json_response(&url, &body, "Kick VOD playback")
            .await
    }

    async fn send_with_retry<F>(
        client: &reqwest::Client,
        context: &str,
        make_request: &F,
    ) -> Result<reqwest::Response>
    where
        F: Fn(&reqwest::Client) -> reqwest::RequestBuilder,
    {
        let request = make_request(client);
        let retry = request.try_clone();
        match request.send().await {
            Ok(response) => Ok(response),
            Err(first) => match retry {
                Some(retry) => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    retry
                        .send()
                        .await
                        .map_err(|e| network_context_error(context, &e))
                }
                None => Err(network_context_error(context, &first)),
            },
        }
    }

    async fn send_json_response<F>(&self, context: &str, make_request: F) -> Result<(u16, Value)>
    where
        F: Fn(&reqwest::Client) -> reqwest::RequestBuilder,
    {
        let response = match Self::send_with_retry(&self.client, context, &make_request).await {
            Ok(response) => response,
            Err(primary) => {
                match Self::send_with_retry(&self.fallback_client, context, &make_request).await {
                    Ok(response) => response,
                    Err(fallback) => {
                        return Err(AppError::new(
                            ErrorKind::Network,
                            "network_error",
                            format!(
                                "{}; fallback request failed: {}",
                                primary.message, fallback.message
                            ),
                            fallback.recovery,
                        )
                        .retryable(true));
                    }
                }
            }
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok((status, body))
    }

    async fn get_json_response(&self, url: &str, context: &str) -> Result<(u16, Value)> {
        validate_remote_url(url, self.config.allow_loopback_http)?;
        let url = url.to_string();
        self.send_json_response(context, move |client| {
            client.get(&url).header("Accept", "application/json")
        })
        .await
    }

    async fn post_json_response(
        &self,
        url: &str,
        payload: &Value,
        context: &str,
    ) -> Result<(u16, Value)> {
        validate_remote_url(url, self.config.allow_loopback_http)?;
        let url = url.to_string();
        let payload = payload.clone();
        self.send_json_response(context, move |client| {
            client
                .post(&url)
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .json(&payload)
        })
        .await
    }
}

fn json_id(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

fn vod_not_found(id: &str) -> AppError {
    AppError::new(
        ErrorKind::HttpStatus,
        "not_found",
        format!("Kick VOD {id} was not found or is not public"),
        "Check the VOD link. Private or subscriber-only VODs need a Kick login and are not supported.",
    )
}

fn kick_request_blocked(status: u16) -> AppError {
    AppError::new(
        ErrorKind::NeedsInput,
        "kick_request_blocked",
        format!("Kick blocked the VOD metadata request (HTTP {status})"),
        "Try again later. This app does not bypass Kick's access controls. Public VOD pages work without login; subscriber-only VODs are not supported.",
    )
}

fn vod_still_recording() -> AppError {
    AppError::new(
        ErrorKind::LivePlaylist,
        "vod_still_recording",
        "this Kick VOD is still recording",
        "Wait until the stream ends and the VOD is complete, then retry.",
    )
}

fn subscriber_only_error() -> AppError {
    AppError::needs_input(
        "this Kick VOD is for subscribers only",
        "Use a public VOD, or download your own VOD from https://dashboard.kick.com/studio/vods and import the file.",
    )
}

fn private_vod_error() -> AppError {
    AppError::needs_input(
        "this Kick VOD is private",
        "Use a public VOD, or download your own VOD from https://dashboard.kick.com/studio/vods and import the file.",
    )
}

fn parse_vod_response(
    status: u16,
    body: &Value,
    channel: &str,
    id: &str,
    page_url: &str,
    allow_loopback_http: bool,
) -> Result<KickVodResolution> {
    if status == 404 || status == 410 {
        return Err(vod_not_found(id));
    }
    if status == 401 || status == 403 {
        return Err(kick_request_blocked(status));
    }
    if !(200..300).contains(&status) {
        return Err(AppError::http_status(status, "Kick VOD metadata"));
    }
    parse_vod_detail(body, channel, id, page_url, allow_loopback_http)
}

fn parse_vod_detail(
    body: &Value,
    channel: &str,
    id: &str,
    page_url: &str,
    allow_loopback_http: bool,
) -> Result<KickVodResolution> {
    let data = body
        .get("data")
        .filter(|value| value.is_object())
        .ok_or_else(|| vod_not_found(id))?;
    let status = data
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    if status == "subscriber_only" {
        return Err(subscriber_only_error());
    }
    if status == "private" {
        return Err(private_vod_error());
    }
    let is_live = data
        .get("is_live")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_live {
        return Err(vod_still_recording());
    }
    let recording_url = data
        .get("recording_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::NeedsInput,
                "vod_not_ready",
                format!("Kick VOD {id} has no recording URL yet"),
                "Wait a few minutes for Kick to finish processing the VOD, then retry.",
            )
        })?;
    validate_remote_url(recording_url, allow_loopback_http)?;

    let channel_obj = data.get("channel");
    let channel_slug = channel_obj
        .and_then(|value| value.get("slug"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(channel)
        .to_string();
    let channel_name = channel_obj
        .and_then(|value| value.get("username"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(&channel_slug)
        .to_string();
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("Kick VOD")
        .to_string();
    let category = data
        .get("category")
        .and_then(|value| value.get("name"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let duration_seconds = data.get("duration").and_then(Value::as_u64);
    let start_time = data
        .get("start_time")
        .and_then(Value::as_str)
        .map(str::to_string);
    let metadata = KickVodMetadata {
        id: data
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string(),
        channel_slug,
        channel_name,
        title,
        category,
        duration_seconds,
        status,
        is_live,
        start_time,
        page_url: page_url.to_string(),
    };
    Ok(KickVodResolution {
        media_url: recording_url.to_string(),
        metadata,
    })
}

fn parse_playback_fallback(
    playback: &Value,
    channel: &str,
    id: &str,
    page_url: &str,
    allow_loopback_http: bool,
) -> Result<KickVodResolution> {
    let session = playback.get("video_session");
    let media_url = playback
        .get("playback_url")
        .and_then(|value| value.get("vod"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| vod_not_found(id))?;
    validate_remote_url(media_url, allow_loopback_http)?;
    let status = session
        .and_then(|value| value.get("video_stream_status"))
        .and_then(Value::as_str)
        .unwrap_or("public")
        .to_string();
    if status == "live" {
        return Err(vod_still_recording());
    }
    let channel_name = session
        .and_then(|value| value.get("video_series"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or(channel)
        .to_string();
    let title = session
        .and_then(|value| value.get("video_title"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .unwrap_or("Kick VOD")
        .to_string();
    let category = session
        .and_then(|value| value.get("video_content_type"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let duration_seconds = session
        .and_then(|value| value.get("video_duration"))
        .and_then(Value::as_u64);
    Ok(KickVodResolution {
        media_url: media_url.to_string(),
        metadata: KickVodMetadata {
            id: id.to_string(),
            channel_slug: channel.to_string(),
            channel_name,
            title,
            category,
            duration_seconds,
            status,
            is_live: false,
            start_time: None,
            page_url: page_url.to_string(),
        },
    })
}

fn network_context_error(context: &str, err: &reqwest::Error) -> AppError {
    let mut app = AppError::network(format!("{context} failed: {}", redact_error(err)));
    if err.is_connect() {
        app.recovery = "Check the network connection and retry. Kick or a local firewall, antivirus or VPN may have closed the connection.".to_string();
    }
    app
}

fn redact_error(err: &reqwest::Error) -> String {
    let mut message = err.to_string();
    if let Some(url) = err.url() {
        let raw = url.as_str();
        let redacted = redact_url(raw);
        if raw != redacted {
            message = message.replace(raw, &redacted);
        }
        let suffix = format!("(url {redacted})");
        if !message.contains(&suffix) {
            message = format!("{message} {suffix}");
        }
    }
    let mut details: Vec<String> = Vec::new();
    let mut cause = std::error::Error::source(err);
    while let Some(err) = cause {
        let text = err.to_string();
        if !text.is_empty()
            && !message.contains(&text)
            && !details.iter().any(|detail| detail == &text)
            && !details.iter().any(|detail| text.contains(detail))
        {
            details.push(text);
        }
        cause = err.source();
    }
    if !details.is_empty() {
        message = format!("{message}: {}", details.join(": "));
    }
    message
}

#[async_trait]
impl Provider for KickProvider {
    fn name(&self) -> &'static str {
        "kick"
    }

    fn capabilities(&self) -> Capabilities {
        Self::capabilities_for_config(&self.config)
    }

    async fn resolve_source(&self, input: &str) -> Result<ResolvedSource> {
        match classify_source(input)? {
            SourceInput::Channel { slug, url, .. } => Ok(ResolvedSource::Channel {
                channel: ChannelRef {
                    provider: "kick".to_string(),
                    slug,
                    url,
                },
            }),
            SourceInput::VodPage {
                channel,
                id,
                url,
                ..
            } => {
                let resolution = self.resolve_vod_page(&channel, &id, &url).await?;
                Ok(ResolvedSource::KickVod {
                    url: resolution.media_url,
                    metadata: resolution.metadata,
                })
            }
            SourceInput::ClipPage { id, url, .. } => Ok(ResolvedSource::UnsupportedPage {
                provider: "kick".to_string(),
                media_type: KickMediaKind::Clip,
                page_url: url,
                recovery: format!(
                    "Kick clip page {id} is not supported. Use the native clip download action on Kick, then import the local file."
                ),
            }),
            SourceInput::HlsPlaylist { url } => Ok(ResolvedSource::HlsPlaylist { url }),
            SourceInput::DirectMp4 { url } => Ok(ResolvedSource::DirectMp4 { url }),
            SourceInput::LocalFile { path } => Ok(ResolvedSource::LocalFile { path }),
        }
    }

    async fn lookup_channel(&self, slug: &str) -> Result<ChannelMetadata> {
        self.lookup_channel_impl(slug).await
    }

    async fn resolve_media(&self, source_ref: &str) -> Result<ResolvedSource> {
        self.resolve_source(source_ref).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> KickProviderConfig {
        KickProviderConfig {
            api_base: "https://api.kick.com/public/v1".into(),
            web_api_base: "https://web.kick.com/api/v1".into(),
            access_token: None,
            credential_broker: None,
            allow_loopback_http: false,
        }
    }

    #[test]
    fn capability_matrix_without_credentials() {
        let caps = KickProvider::capabilities_for_config(&config());
        assert!(!caps.is_supported(Capability::ChannelLookup));
        assert!(!caps.is_supported(Capability::VodListing));
        assert!(!caps.is_supported(Capability::ClipListing));
        assert!(caps.is_supported(Capability::MediaResolution));
        assert!(!caps.is_supported(Capability::ChannelDownload));
        assert!(caps.is_supported(Capability::DirectHlsPlaylist));
        assert!(caps.is_supported(Capability::DirectMp4));
        assert!(caps.is_supported(Capability::LocalImport));
    }

    #[test]
    fn capability_matrix_with_token_enables_lookup_only() {
        let mut cfg = config();
        cfg.access_token = Some("token".into());
        let caps = KickProvider::capabilities_for_config(&cfg);
        assert!(caps.is_supported(Capability::ChannelLookup));
        assert!(!caps.is_supported(Capability::VodListing));
        assert!(caps.is_supported(Capability::MediaResolution));
    }

    async fn start_mock_server() -> (String, tokio::task::JoinHandle<()>) {
        use axum::{
            extract::Path,
            http::StatusCode,
            routing::{get, post},
            Json, Router,
        };

        async fn playback(Path(id): Path<String>) -> (StatusCode, Json<Value>) {
            match id.as_str() {
                "blocked-vod" => (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": "Request blocked by security policy."})),
                ),
                "public-vod" | "subscriber-vod" | "live-vod" | "missing-detail"
                | "blocked-detail" => {
                    let stream_status = if id == "live-vod" { "live" } else { "vod" };
                    let vod_url = if id == "public-vod" {
                        "https://stream.kick.com/example/master.m3u8"
                    } else {
                        ""
                    };
                    (
                        StatusCode::OK,
                        Json(json!({
                            "playback_url": {"vod": vod_url},
                            "video_session": {
                                "creator_id": "101396778",
                                "video_stream_status": stream_status,
                                "video_title": "Playback title",
                                "video_series": "Example",
                                "video_content_type": "Test category",
                                "video_duration": 120
                            }
                        })),
                    )
                }
                _ => (
                    StatusCode::NOT_FOUND,
                    Json(json!({"data": {"type": "not_found", "message": "Video not found"}})),
                ),
            }
        }

        async fn detail(
            Path((_channel_id, id)): Path<(String, String)>,
        ) -> (StatusCode, Json<Value>) {
            match id.as_str() {
                "public-vod" => (
                    StatusCode::OK,
                    Json(json!({
                        "data": {
                            "id": "public-vod",
                            "title": "Test VOD",
                            "status": "public",
                            "is_live": false,
                            "duration": 120,
                            "start_time": "2026-12-17T15:10:56Z",
                            "recording_url": "https://stream.kick.com/example/master.m3u8",
                            "category": {"name": "Test category"},
                            "channel": {"id": 101396778, "slug": "example", "username": "Example"}
                        },
                        "message": "Success"
                    })),
                ),
                "subscriber-vod" => (
                    StatusCode::OK,
                    Json(json!({
                        "data": {
                            "id": "subscriber-vod",
                            "status": "subscriber_only",
                            "is_live": false,
                            "recording_url": "https://stream.kick.com/example/master.m3u8"
                        }
                    })),
                ),
                "live-vod" => (
                    StatusCode::OK,
                    Json(json!({
                        "data": {
                            "id": "live-vod",
                            "status": "public",
                            "is_live": true,
                            "recording_url": "https://stream.kick.com/example/master.m3u8"
                        }
                    })),
                ),
                "blocked-detail" => (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": "Request blocked by security policy."})),
                ),
                _ => (
                    StatusCode::NOT_FOUND,
                    Json(json!({"data": null, "message": "Not found"})),
                ),
            }
        }

        let app = Router::new()
            .route("/api/v1/stream/:id/playback", post(playback))
            .route("/api/v1/channels/:channel_id/videos/:id", get(detail));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}/api/v1"), handle)
    }

    fn loopback_config(web_api_base: &str) -> KickProviderConfig {
        KickProviderConfig {
            api_base: "https://api.kick.com/public/v1".into(),
            web_api_base: web_api_base.into(),
            access_token: None,
            credential_broker: None,
            allow_loopback_http: true,
        }
    }

    #[tokio::test]
    async fn resolves_public_vod_response() {
        let (base, handle) = start_mock_server().await;
        let provider = KickProvider::new(loopback_config(&base)).unwrap();
        let resolved = provider
            .resolve_source("https://kick.com/example/videos/public-vod")
            .await
            .unwrap();
        match resolved {
            ResolvedSource::KickVod { url, metadata } => {
                assert_eq!(url, "https://stream.kick.com/example/master.m3u8");
                assert_eq!(metadata.id, "public-vod");
                assert_eq!(metadata.title, "Test VOD");
                assert_eq!(metadata.channel_slug, "example");
                assert_eq!(metadata.channel_name, "Example");
                assert_eq!(metadata.category.as_deref(), Some("Test category"));
                assert_eq!(metadata.duration_seconds, Some(120));
                assert_eq!(metadata.status, "public");
                assert!(!metadata.is_live);
                assert_eq!(
                    metadata.page_url,
                    "https://kick.com/example/videos/public-vod"
                );
            }
            other => panic!("unexpected resolved source: {other:?}"),
        }
        handle.abort();
    }

    #[tokio::test]
    async fn reports_missing_vod_response() {
        let (base, handle) = start_mock_server().await;
        let provider = KickProvider::new(loopback_config(&base)).unwrap();
        let err = provider
            .resolve_source("https://kick.com/example/videos/missing-vod")
            .await
            .unwrap_err();
        assert_eq!(err.code, "not_found");

        let err = provider
            .resolve_source("https://kick.com/example/videos/missing-detail")
            .await
            .unwrap_err();
        assert_eq!(err.code, "not_found");
        handle.abort();
    }

    #[tokio::test]
    async fn rejects_subscriber_only_vod_response() {
        let (base, handle) = start_mock_server().await;
        let provider = KickProvider::new(loopback_config(&base)).unwrap();
        let err = provider
            .resolve_source("https://kick.com/example/videos/subscriber-vod")
            .await
            .unwrap_err();
        assert_eq!(err.code, "needs_input");
        assert!(err.message.contains("subscribers only"));
        handle.abort();
    }

    #[tokio::test]
    async fn rejects_live_vod_response() {
        let (base, handle) = start_mock_server().await;
        let provider = KickProvider::new(loopback_config(&base)).unwrap();
        let err = provider
            .resolve_source("https://kick.com/example/videos/live-vod")
            .await
            .unwrap_err();
        assert_eq!(err.code, "vod_still_recording");
        handle.abort();
    }

    #[tokio::test]
    async fn reports_blocked_vod_response() {
        let (base, handle) = start_mock_server().await;
        let provider = KickProvider::new(loopback_config(&base)).unwrap();

        let err = provider
            .resolve_source("https://kick.com/example/videos/blocked-vod")
            .await
            .unwrap_err();
        assert_eq!(err.code, "kick_request_blocked");
        assert!(err.message.contains("HTTP 403"));

        let err = provider
            .resolve_source("https://kick.com/example/videos/blocked-detail")
            .await
            .unwrap_err();
        assert_eq!(err.code, "kick_request_blocked");
        assert!(err.message.contains("HTTP 403"));
        handle.abort();
    }

    #[tokio::test]
    async fn falls_back_to_second_client_when_primary_fails() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let (base, handle) = start_mock_server().await;
        let dead_base = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            drop(listener);
            format!("http://{addr}")
        };
        let primary = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let fallback = reqwest::Client::builder().build().unwrap();
        let provider = KickProvider::with_clients(loopback_config(&base), primary, fallback);

        let calls = AtomicUsize::new(0);
        let dead_playback = format!("{dead_base}/api/v1/stream/public-vod/playback");
        let live_playback = format!("{base}/stream/public-vod/playback");
        let (status, body) = provider
            .send_json_response("Fallback test", |client| {
                let target = if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    &dead_playback
                } else {
                    &live_playback
                };
                client
                    .post(target)
                    .header("Accept", "application/json")
                    .header("Content-Type", "application/json")
                    .json(&json!({}))
            })
            .await
            .unwrap();

        assert_eq!(status, 200);
        assert_eq!(
            body.pointer("/video_session/creator_id")
                .and_then(Value::as_str),
            Some("101396778")
        );
        assert!(calls.load(Ordering::SeqCst) >= 2);
        handle.abort();
    }

    #[test]
    fn rejects_missing_recording_url() {
        let body = json!({"data": {"status": "public", "is_live": false, "recording_url": ""}});
        let err =
            parse_vod_detail(&body, "c", "id", "https://kick.com/c/videos/id", false).unwrap_err();
        assert_eq!(err.code, "vod_not_ready");
    }
}

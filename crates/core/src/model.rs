//! Serializable job request and progress contracts.

use serde::{Deserialize, Serialize};

/// One-based user-facing range is stored as checked microseconds. End is exclusive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRange {
    pub id: String,
    pub start_us: u64,
    pub end_us: u64,
}

impl TimeRange {
    pub fn new(id: impl Into<String>, start_us: u64, end_us: u64) -> Self {
        Self {
            id: id.into(),
            start_us,
            end_us,
        }
    }

    pub fn duration_us(&self) -> u64 {
        self.end_us.saturating_sub(self.start_us)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OutputMode {
    #[default]
    Separate,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TrimMode {
    Accurate,
    #[default]
    Fast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    #[default]
    Mp4,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Quality {
    Name(String),
    #[serde(deserialize_with = "de_quality_index")]
    Index(usize),
}

fn de_quality_index<'de, D>(deserializer: D) -> Result<usize, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    value
        .as_u64()
        .map(|v| v as usize)
        .ok_or_else(|| serde::de::Error::custom("quality must be a string or index"))
}

impl Quality {
    pub fn as_name(&self) -> String {
        match self {
            Quality::Name(name) => name.clone(),
            Quality::Index(index) => format!("#{index}"),
        }
    }
}

/// Engine request matching the specification example.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineRequest {
    pub source_id: String,
    #[serde(default = "default_quality")]
    pub quality: Quality,
    #[serde(default)]
    pub full: bool,
    #[serde(default)]
    pub ranges: Vec<TimeRange>,
    #[serde(default)]
    pub output: OutputMode,
    #[serde(default)]
    pub mode: TrimMode,
    #[serde(default)]
    pub container: Container,
    #[serde(default = "default_destination")]
    pub destination: String,
}

fn default_quality() -> Quality {
    Quality::Name("best".to_string())
}

fn default_destination() -> String {
    "./exports".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub job_id: String,
    pub revision: u64,
    pub stage: String,
    pub verified_resources: usize,
    pub total_resources: usize,
    pub bytes_downloaded: u64,
    pub bytes_total: Option<u64>,
    pub speed_bps: Option<u64>,
    pub eta_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spec_example_request() {
        let raw = r#"{
            "source_id": "fixture-vod-4h",
            "quality": "best",
            "full": false,
            "ranges": [
                {"id":"A","start_us":3600000000,"end_us":7200000000},
                {"id":"B","start_us":9000000000,"end_us":10800000000}
            ],
            "output": "merged",
            "mode": "accurate",
            "container": "mp4",
            "destination": "./exports"
        }"#;
        let request: EngineRequest = serde_json::from_str(raw).unwrap();
        assert_eq!(request.ranges.len(), 2);
        assert_eq!(request.ranges[0].start_us, 3_600_000_000);
        assert_eq!(request.output, OutputMode::Merged);
        assert_eq!(request.mode, TrimMode::Accurate);
        assert_eq!(request.container, Container::Mp4);
    }
}

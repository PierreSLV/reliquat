// SPDX-License-Identifier: GPL-3.0-or-later
use super::{Budget, Data, Error, Group, Limit, Model};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

fn timestamp(data: &Value) -> Option<DateTime<Utc>> {
    data.as_str()
        .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
        .filter(|t| t.timestamp() > 0)
        .map(|t| t.with_timezone(&Utc))
}

fn percent(value: Option<f64>) -> Option<f32> {
    value
        .filter(|v| (0.0..=100.0).contains(v))
        .map(|v| v as f32)
}

fn label(value: &Value) -> Option<String> {
    let v = value.as_str()?.trim();
    (!v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control)).then(|| v.to_owned())
}

pub(super) fn copilot(value: &Value) -> Result<Data, Error> {
    let values = value["quotaSnapshots"].as_object().ok_or(Error::Invalid)?;
    let limits = values
        .iter()
        .take(32)
        .filter_map(|(key, item)| {
            let unlimited = item["isUnlimited"].as_bool().unwrap_or(false)
                || item["entitlementRequests"].as_i64() == Some(-1);
            let remaining_percent = if unlimited {
                None
            } else {
                percent(item["remainingPercentage"].as_f64())
            };
            if !unlimited && remaining_percent.is_none() {
                return None;
            }
            if key.len() > 128 || key.chars().any(char::is_control) {
                return None;
            }
            Some(Limit {
                key: key.clone(),
                window: String::new(),
                remaining_percent,
                unlimited,
                reset: timestamp(&item["resetDate"]),
            })
        })
        .collect();
    Ok(Data::Quotas(vec![Group {
        name: String::new(),
        limits,
    }]))
}

pub(super) fn antigravity(value: &Value) -> Result<Data, Error> {
    let data = match value.get("command") {
        Some(command) if command["name"] == "usage" && command["success"] != false => {
            &command["data"]
        }
        Some(_) => return Err(Error::Invalid),
        None => value,
    };
    let groups = data["groups"].as_array().ok_or(Error::Invalid)?;
    let mut out = Vec::new();
    for group in groups.iter().take(20) {
        let (Some(name), Some(buckets)) = (label(&group["name"]), group["buckets"].as_array())
        else {
            continue;
        };
        let mut limits = Vec::new();
        for bucket in buckets.iter().take(20) {
            let Some(remaining_percent) = percent(
                bucket["remaining_fraction"]
                    .as_f64()
                    .or_else(|| bucket["remainingFraction"].as_f64())
                    .map(|x| x * 100.),
            ) else {
                continue;
            };
            let Some(key) = label(&bucket["id"]).or_else(|| label(&bucket["name"])) else {
                continue;
            };
            limits.push(Limit {
                key,
                window: label(&bucket["window"]).unwrap_or_default(),
                remaining_percent: Some(remaining_percent),
                unlimited: false,
                reset: timestamp(
                    bucket
                        .get("reset_time")
                        .or_else(|| bucket.get("resetTime"))
                        .unwrap_or(&Value::Null),
                ),
            });
        }
        if !limits.is_empty() {
            limits.sort_by_key(|l| match l.window.as_str() {
                "5h" => 0,
                "weekly" => 1,
                _ => 2,
            });
            out.push(Group { name, limits });
        }
    }
    Ok(Data::Quotas(out))
}

#[derive(Deserialize)]
struct LmResponse {
    models: Vec<LmModel>,
}
#[derive(Deserialize)]
struct LmModel {
    key: String,
    display_name: Option<String>,
    quantization: Option<LmQuant>,
    size_bytes: Option<u64>,
    loaded_instances: Vec<LmInstance>,
}
#[derive(Deserialize)]
struct LmQuant {
    name: Option<String>,
}
#[derive(Deserialize)]
struct LmInstance {
    config: Option<LmInstanceConfig>,
}
#[derive(Deserialize)]
struct LmInstanceConfig {
    context_length: Option<u32>,
}

pub(super) fn lm_studio(value: &Value) -> Result<Data, Error> {
    let data: LmResponse = LmResponse::deserialize(value).map_err(|_| Error::Invalid)?;
    Ok(Data::Models(
        data.models
            .into_iter()
            .map(|m| Model {
                name: m
                    .display_name
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(m.key),
                quantization: m.quantization.and_then(|q| q.name),
                size_bytes: m.size_bytes,
                contexts: m
                    .loaded_instances
                    .into_iter()
                    .map(|i| i.config.and_then(|c| c.context_length).filter(|n| *n > 0))
                    .collect(),
            })
            .collect(),
    ))
}

pub(super) fn openrouter(value: &Value) -> Result<Data, Error> {
    let data = value["data"].as_object().ok_or(Error::Invalid)?;
    let usd = |key| {
        data.get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.)
    };
    let spent = usd("usage").ok_or(Error::Invalid)?;
    Ok(Data::Budget(Budget {
        remaining: usd("limit_remaining"),
        limit: usd("limit"),
        reset_period: data.get("limit_reset").and_then(label),
        spent,
        daily: usd("usage_daily"),
        weekly: usd("usage_weekly"),
        monthly: usd("usage_monthly"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn copilot_preserves_unlimited_and_real_zero() {
        let Data::Quotas(groups) = copilot(&json!({"quotaSnapshots": {
            "premium_interactions":{"remainingPercentage":0,"resetDate":"2030-01-01T10:00:00Z"},
            "chat":{"entitlementRequests":-1,"remainingPercentage":100},
            "completions":{"entitlementRequests":0}
        }}))
        .unwrap() else {
            panic!()
        };
        let limits = &groups[0].limits;
        assert_eq!(limits.len(), 2);
        assert!(
            limits
                .iter()
                .any(|l| l.key == "chat" && l.unlimited && l.remaining_percent.is_none())
        );
        assert!(limits.iter().any(|l| l.key == "premium_interactions"
            && l.remaining_percent == Some(0.)
            && l.reset.is_some()));
        assert!(copilot(&json!({"usage":123})).is_err());
    }

    #[test]
    fn antigravity_keeps_the_two_windows_in_their_own_group() {
        let Data::Quotas(groups) = antigravity(&json!({"command":{"name":"usage","data":{"groups":[
            {"name":"Gemini","buckets":[
                {"id":"week","window":"weekly","remaining_fraction":0.83,"reset_time":"2030-01-02T00:00:00Z"},
                {"id":"session","window":"5h","remainingFraction":0.5,"resetTime":"2030-01-01T16:00:00Z"},
                {"id":"undefined","window":"5h"}
            ]},
            {"name":"Other","buckets":[{"id":"other","window":"weekly","remaining_fraction":1}]}
        ]}}})).unwrap() else { panic!() };
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].limits.len(), 2);
        assert_eq!(groups[0].limits[0].window, "5h");
        assert_eq!(groups[0].limits[0].remaining_percent, Some(50.));
        assert_eq!(groups[1].limits[0].remaining_percent, Some(100.));
        assert!(
            antigravity(&json!({"command":{"name":"usage","success":false,"data":{"groups":[]}}}))
                .is_err()
        );
    }

    #[test]
    fn lm_studio_keeps_each_loaded_instance_and_available_model() {
        let Data::Models(models) = lm_studio(&json!({"models":[
            {"key":"test-a","display_name":"Example","size_bytes":7,"quantization":{"name":"Q4"},"loaded_instances":[
              {"id":"a","config":{"context_length":4096}},{"id":"b","config":{}}
            ]},
            {"key":"test-b","loaded_instances":[]}
        ]})).unwrap() else { panic!() };
        assert_eq!(models[0].contexts, [Some(4096), None]);
        assert_eq!(models[0].quantization.as_deref(), Some("Q4"));
        assert!(models[1].contexts.is_empty());
    }

    #[test]
    fn openrouter_reads_key_cap_without_deriving_it_from_lifetime_spend() {
        let Data::Budget(budget) = openrouter(&json!({"data":{
            "limit":10,"limit_remaining":7.5,"limit_reset":"monthly","usage":19,"usage_monthly":2.5
        }}))
        .unwrap() else {
            panic!()
        };
        assert_eq!(budget.remaining, Some(7.5));
        assert_eq!(budget.spent, 19.);
        let Data::Budget(budget) =
            openrouter(&json!({"data":{"limit":null,"limit_remaining":null,"usage":3}})).unwrap()
        else {
            panic!()
        };
        assert!(budget.remaining.is_none() && budget.limit.is_none());
    }
}

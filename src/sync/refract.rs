use crate::auth::RefractAuth;
use crate::sync::{GameContext, LibraryLookup, PlayState, SyncTarget, TargetGameId};
use async_trait::async_trait;
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct LibraryGame {
    pub refract_id: String,
    pub rmdb_id: Option<String>,
    pub title: String,
    pub year: Option<i64>,
}

pub struct RefractTarget {
    pub auth: RefractAuth,
    client: reqwest::Client,
}

fn normalize_title(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

impl RefractTarget {
    pub fn new(auth: RefractAuth) -> Self {
        Self {
            auth,
            client: reqwest::Client::new(),
        }
    }

    async fn send_with_token(
        &self,
        build: impl Fn(&reqwest::Client, String) -> reqwest::RequestBuilder,
    ) -> anyhow::Result<reqwest::Response> {
        let token = self.auth.bearer().await?;
        let resp = build(&self.client, token).send().await?;
        if resp.status().as_u16() == 401 {
            self.auth.invalidate_access_token().await;
            let token = self.auth.bearer().await?;
            return Ok(build(&self.client, token).send().await?);
        }
        Ok(resp)
    }

    pub async fn list_games(&self) -> anyhow::Result<Vec<LibraryGame>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..50 {
            let resp = self
                .send_with_token(|client, token| {
                    let mut req = client
                        .get("https://getrefract.app/v1/games/library")
                        .query(&[("limit", "50")])
                        .bearer_auth(token);
                    if let Some(ref c) = cursor {
                        req = req.query(&[("cursor", c.as_str())]);
                    }
                    req
                })
                .await?;
            if !resp.status().is_success() {
                let text = resp.text().await.unwrap_or_default();
                anyhow::bail!("refract library request failed: {}", text);
            }
            let v: Value = resp.json().await?;
            if let Some(data) = v.get("data").and_then(|d| d.as_array()) {
                for item in data {
                    let Some(id) = item
                        .get("ids")
                        .and_then(|i| i.get("refract"))
                        .and_then(|r| r.as_str())
                    else {
                        continue;
                    };
                    let rmdb_id = item
                        .get("ids")
                        .and_then(|i| i.get("rmdb"))
                        .and_then(|r| r.as_str())
                        .map(|s| s.to_string());
                    let title = item.get("title").and_then(|t| t.as_str()).unwrap_or("").to_string();
                    let year = item.get("year").and_then(|y| y.as_i64());
                    out.push(LibraryGame {
                        refract_id: id.to_string(),
                        rmdb_id,
                        title,
                        year,
                    });
                }
            }
            let has_more = v.get("has_more").and_then(|h| h.as_bool()).unwrap_or(false);
            cursor = v.get("next_cursor").and_then(|c| c.as_str()).map(|s| s.to_string());
            if !has_more || cursor.is_none() {
                break;
            }
        }
        out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        Ok(out)
    }

    /// Look up RMDB id for a Refract game id via library item.
    pub async fn rmdb_id_for(&self, refract_id: &str) -> Option<String> {
        let id = refract_id.to_string();
        let resp = self
            .send_with_token(|client, token| {
                client
                    .get(format!("https://getrefract.app/v1/games/library/{}", id))
                    .bearer_auth(token)
            })
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let v: Value = resp.json().await.ok()?;
        v.get("ids")
            .and_then(|i| i.get("rmdb"))
            .and_then(|r| r.as_str())
            .map(|s| s.to_string())
    }
}

#[async_trait]
impl SyncTarget for RefractTarget {
    fn name(&self) -> &'static str {
        "refract"
    }

    async fn find_game(&self, ctx: &GameContext) -> anyhow::Result<Option<TargetGameId>> {
        // 1. Direct Refract ID from rule or session
        if let Some(ref rid) = ctx.refract_id {
            if !rid.is_empty() && !rid.starts_with("rule:") {
                return Ok(Some(TargetGameId(rid.clone())));
            }
        }
        // 2. Search by Steam SKU
        for sid in &ctx.steam_ids {
            let sid = sid.clone();
            let resp = self
                .send_with_token(|client, token| {
                    client
                        .get(format!(
                            "https://getrefract.app/v1/search/steam/{}?type=game",
                            sid
                        ))
                        .bearer_auth(token)
                })
                .await?;
            if !resp.status().is_success() {
                continue;
            }
            let v: Value = resp.json().await?;
            if let Some(data) = v.get("data").and_then(|d| d.as_array()) {
                if let Some(first) = data.first() {
                    if let Some(rid) = first
                        .get("ids")
                        .and_then(|i| i.get("refract"))
                        .and_then(|r| r.as_str())
                    {
                        return Ok(Some(TargetGameId(rid.to_string())));
                    }
                }
            }
        }
        // 3. Normalized title match against the member's games library
        if !ctx.name.is_empty() {
            let target_norm = normalize_title(&ctx.name);
            if let Ok(lib) = self.list_games().await {
                for g in lib {
                    if normalize_title(&g.title) == target_norm {
                        return Ok(Some(TargetGameId(g.refract_id)));
                    }
                }
            }
        }
        Ok(None)
    }

    async fn lookup_library(&self, id: &TargetGameId) -> anyhow::Result<LibraryLookup> {
        let id = id.0.clone();
        let resp = self
            .send_with_token(|client, token| {
                client
                    .get(format!("https://getrefract.app/v1/games/library/{}", id))
                    .bearer_auth(token)
            })
            .await?;
        if resp.status().as_u16() == 404 {
            return Ok(LibraryLookup::NotInLibrary);
        }
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("refract library lookup failed ({}): {}", status, text);
        }
        let v: Value = resp.json().await?;
        let play = v.get("play").filter(|p| !p.is_null());
        let state = play.map(|p| {
            let mins = p
                .get("playtime_minutes")
                .and_then(|m| m.as_u64())
                .unwrap_or(0) as u32;
            let mut platform_ids = Vec::new();
            if let Some(platforms) = p.get("platforms").and_then(|pl| pl.as_array()) {
                for plat in platforms {
                    if let Some(ids) = plat.get("ids").and_then(|i| i.as_array()) {
                        for pid in ids {
                            if let Some(s) = pid.as_str() {
                                platform_ids.push(s.to_string());
                            }
                        }
                    }
                }
            }
            PlayState {
                playtime_minutes: mins,
                platform_ids,
            }
        });
        Ok(LibraryLookup::InLibrary(state))
    }

    async fn update_playtime(
        &self,
        id: &TargetGameId,
        total_minutes: u32,
        platform_ids: Option<Vec<String>>,
        first_entry: bool,
    ) -> anyhow::Result<()> {
        let id = id.0.clone();
        let platform_ids = platform_ids.clone();
        let resp = self
            .send_with_token(|client, token| {
                let mut body = serde_json::json!({ "playtime_minutes": total_minutes });
                if first_entry {
                    body["first_entry"] = serde_json::json!("session");
                }
                if let Some(ref pids) = platform_ids {
                    if !pids.is_empty() {
                        body["platform_ids"] = serde_json::json!(pids);
                    }
                }
                client
                    .put(format!(
                        "https://getrefract.app/v1/games/library/{}/play",
                        id
                    ))
                    .bearer_auth(token)
                    .json(&body)
            })
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("refract update failed ({}): {}", status, text);
        }
        Ok(())
    }
}

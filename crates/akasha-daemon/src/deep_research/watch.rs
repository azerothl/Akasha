//! Persistent opt-in watches. No credentials or per-run grants are copied.
use super::{engine, types::EngineConfig, ResearchContext, ResearchStore};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::path::Path;
use uuid::Uuid;
const PATH: &str = "/api/research/deep/watches";
fn db(root: &Path) -> anyhow::Result<Connection> {
    let c = Connection::open(root.join("research-watches.sqlite3"))?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS watches (id TEXT PRIMARY KEY,topic TEXT UNIQUE NOT NULL,rounds INTEGER NOT NULL,days INTEGER NOT NULL,due INTEGER NOT NULL,active TEXT,latest TEXT,previous TEXT,error TEXT);")?;
    Ok(c)
}
fn add(
    c: &Connection,
    topic: &str,
    days: i64,
    rounds: u32,
    now: i64,
    baseline: &str,
) -> anyhow::Result<String> {
    anyhow::ensure!(matches!(days, 1 | 7) && !topic.is_empty() && topic.len() <= 16000);
    let id = Uuid::new_v4().to_string();
    c.execute(
        "INSERT INTO watches(id,topic,rounds,days,due,latest) VALUES(?,?,?,?,?,?)",
        params![
            id,
            topic,
            rounds.clamp(1, 16),
            days,
            now + 86400 * days,
            baseline
        ],
    )?;
    Ok(id)
}
fn snapshot(run: &super::types::DeepResearchRun) -> String {
    json!({"id":run.id,"topic":run.topic,"max_rounds":run.max_rounds,"phase":"done","branches":[],"evolving_report":"","report_markdown":run.report_markdown,"report_meta":run.report_meta,"finished_at":run.finished_at}).to_string()
}
async fn route(
    ctx: &ResearchContext,
    method: &str,
    path: &str,
    data: Value,
) -> anyhow::Result<Value> {
    let now = chrono::Utc::now().timestamp();
    if path == PATH && method == "POST" {
        anyhow::ensure!(data["allow_recurring_web"] == true);
        let run = ResearchStore::global()
            .get(data["run_id"].as_str().unwrap_or_default())
            .await
            .ok_or_else(|| anyhow::anyhow!("unknown run"))?;
        anyhow::ensure!(run.report_markdown.is_some());
        let id = add(
            &db(&ctx.data_dir)?,
            &run.topic,
            data["days"].as_i64().unwrap_or(0),
            run.max_rounds,
            now,
            &snapshot(&run),
        )?;
        return Ok(json!({"id":id}));
    }
    if method == "GET" && path == PATH {
        let c = db(&ctx.data_dir)?;
        let mut stmt = c.prepare(
            "SELECT id,topic,days,due,active,error,previous IS NOT NULL FROM watches ORDER BY due",
        )?;
        let rows=stmt.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"topic":r.get::<_,String>(1)?,"days":r.get::<_,i64>(2)?,"due":r.get::<_,i64>(3)?,"active":r.get::<_,Option<String>>(4)?,"error":r.get::<_,Option<String>>(5)?,"changed":r.get::<_,bool>(6)?})))?.collect::<Result<Vec<_>,_>>()?;
        return Ok(json!(rows));
    }
    let rest = path
        .strip_prefix(PATH)
        .unwrap_or_default()
        .trim_start_matches('/');
    let (id, action) = rest.split_once('/').unwrap_or((rest, ""));
    Uuid::parse_str(id)?;
    if method == "GET" && action.is_empty() {
        let (a, b): (String, Option<String>) = db(&ctx.data_dir)?.query_row(
            "SELECT latest,previous FROM watches WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        return Ok(
            json!({"latest":serde_json::from_str::<Value>(&a)?,"previous":b.and_then(|s|serde_json::from_str::<Value>(&s).ok())}),
        );
    }
    anyhow::ensure!(method == "POST");
    if action == "stop" {
        let active: Option<String> = db(&ctx.data_dir)?.query_row(
            "DELETE FROM watches WHERE id=? RETURNING active",
            [id],
            |r| r.get(0),
        )?;
        if let Some(run) = active {
            ResearchStore::global().request_cancel(&run).await;
        }
    } else if action == "refresh" {
        anyhow::ensure!(
            db(&ctx.data_dir)?.execute(
                "UPDATE watches SET due=? WHERE id=? AND active IS NULL",
                params![now, id]
            )? == 1
        );
    } else {
        anyhow::bail!("unknown action")
    }
    Ok(json!({"ok":true}))
}
pub(super) async fn handle(
    ctx: &ResearchContext,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
) -> String {
    match route(
        ctx,
        method,
        path,
        super::parse_json_body(body).unwrap_or_default(),
    )
    .await
    {
        Ok(v) => crate::api_http::json_response("200 OK", &v.to_string()),
        Err(_) => {
            crate::api_http::json_response("400 Bad Request", r#"{"error":"watch_unavailable"}"#)
        }
    }
}
fn claim(c: &Connection, now: i64, run: &str) -> rusqlite::Result<Option<(String, String, u32)>> {
    use rusqlite::OptionalExtension;
    c.query_row("UPDATE watches SET active=?1,error=NULL,due=?2+days*86400 WHERE id=(SELECT id FROM watches WHERE active IS NULL AND due<=?2 ORDER BY due LIMIT 1) RETURNING id,topic,rounds",params![run,now],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()
}
async fn tick(ctx: &ResearchContext) -> anyhow::Result<()> {
    let id = format!("dr_{}", Uuid::new_v4().simple());
    let Some((watch, topic, rounds)) =
        claim(&db(&ctx.data_dir)?, chrono::Utc::now().timestamp(), &id)?
    else {
        return Ok(());
    };
    let config = EngineConfig {
        max_rounds: rounds,
        ..Default::default()
    };
    engine::spawn_with_id(ctx.clone(), topic, config, id.clone(), true);
    for _ in 0..=1250 {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let Some(run) = ResearchStore::global().get(&id).await else {
            continue;
        };
        if run.finished_at.is_none() {
            continue;
        }
        let c = db(&ctx.data_dir)?;
        if run.report_markdown.is_some() {
            c.execute(
                "UPDATE watches SET previous=latest,latest=?,active=NULL WHERE id=? AND active=?",
                params![snapshot(&run), watch, id],
            )?;
        } else {
            c.execute(
                "UPDATE watches SET error=?,active=NULL WHERE id=? AND active=?",
                params![run.error.as_deref().unwrap_or("cancelled"), watch, id],
            )?;
        }
        return Ok(());
    }
    ResearchStore::global().request_cancel(&id).await;
    db(&ctx.data_dir)?.execute(
        "UPDATE watches SET error='timeout',active=NULL WHERE id=? AND active=?",
        params![watch, id],
    )?;
    Ok(())
}
pub fn start(ctx: ResearchContext) {
    tokio::spawn(async move {
        if let Ok(c) = db(&ctx.data_dir) {
            let _ = c.execute(
                "UPDATE watches SET active=NULL,error='interrupted' WHERE active IS NOT NULL",
                [],
            );
        }
        loop {
            if let Err(e) = tick(&ctx).await {
                tracing::warn!("research watch: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watches_survive_restart_and_cannot_overlap() {
        let folder = tempfile::tempdir().unwrap();
        let c = db(folder.path()).unwrap();
        assert!(add(&c, "invalid", 0, 2, 10, "{}").is_err());
        let id = add(&c, "question", 1, 2, 10, "{}").unwrap();
        drop(c);
        let c = db(folder.path()).unwrap();
        assert!(claim(&c, 86409, "first").unwrap().is_none());
        assert_eq!(claim(&c, 86410, "first").unwrap().unwrap().0, id);
        assert!(claim(&c, 250000, "second").unwrap().is_none());
    }
}

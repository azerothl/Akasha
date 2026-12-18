//! Bounded recovery for public reads. Each step uses the normal tool dispatcher.
use std::collections::VecDeque;
use url::Url;

type Call = (String, Vec<String>);

#[derive(Default)]
pub(super) struct Recovery {
    pending: Option<Call>,
    candidates: VecDeque<String>,
    query: Option<String>,
    host: String,
    releases: bool,
    attempts: usize,
    pub(super) source: Option<String>,
}

pub(super) fn denied(result: &str) -> bool {
    [
        "HTTP 401 ",
        "HTTP 403 ",
        "HTTP 429 ",
        "HTTP 451 ",
        "HTTP 503 ",
        "Access error page",
    ]
    .iter()
    .any(|prefix| {
        result
            .strip_prefix("[browser] ")
            .is_some_and(|s| s.starts_with(prefix))
    })
}

fn public_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let domain = url.domain()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && domain.contains('.')
        && !domain.ends_with(".local")
        && !domain.ends_with(".localhost")
        && url.query().is_none()
        && url.fragment().is_none()
        && ![".exe", ".msi", ".zip", ".dmg", ".gz", ".pdf", ".apk"]
            .iter()
            .any(|ext| url.path().to_ascii_lowercase().ends_with(ext)))
    .then_some(url)
}

impl Recovery {
    pub(super) fn take(&mut self, remaining: u32) -> Option<Call> {
        let (_, args) = self.pending.as_ref()?;
        if remaining
            < match args[0].as_str() {
                "snapshot" => 1,
                "navigate" => 2,
                _ => 3,
            }
        {
            self.pending = None;
        }
        self.pending.take()
    }

    fn next_page(&mut self) {
        if self.attempts < 2 {
            if let Some(page) = self.candidates.pop_front() {
                self.attempts += 1;
                self.pending = Some(("browser".into(), vec!["navigate".into(), page]));
            }
        }
    }

    pub(super) fn start(&mut self, blocked: &str, version: bool) {
        if !self.host.is_empty() {
            return;
        }
        let Some(url) = public_url(blocked) else {
            return;
        };
        let domain = url.domain().unwrap();
        self.host = domain.to_string();
        let site = domain.strip_prefix("www.").unwrap_or(domain);
        self.releases = version && url.path().contains("download");
        let query = if self.releases {
            format!("site:{site} download release archive index of")
        } else if let Some(query) = self.query.as_ref() {
            format!("{query} -site:{domain}")
        } else {
            let path = url.path().replace(['/', '-', '_'], " ");
            format!("{site} {path} -site:{domain}")
        };
        self.pending = Some(("web_search".into(), vec![query, "10".into()]));
    }

    pub(super) fn observe(
        &mut self,
        automatic: bool,
        tool: &str,
        args: &[String],
        ok: bool,
        result: &str,
    ) {
        if !automatic {
            if ok && tool == "browser" && args.first().is_some_and(|s| s == "navigate") {
                self.source = None;
            }
            if tool == "web_search" && self.host.is_empty() {
                self.query = args.first().filter(|s| !s.contains("://")).cloned();
            }
            return;
        }
        if !ok {
            self.next_page();
            return;
        }
        if tool == "web_search" {
            let site = self.host.strip_prefix("www.").unwrap_or(&self.host);
            let mut ranked = Vec::new();
            let label = site.split('.').next().unwrap_or(site);
            for line in result.lines() {
                // Titles may contain a literal separator. Only the URL column
                // (never a link later in the snippet) is a navigation target.
                let Some(raw) = line
                    .split(" | ")
                    .skip(1)
                    .find(|s| s.starts_with("https://") || s.starts_with("http://"))
                else {
                    continue;
                };
                let Some(mut page) = public_url(raw) else {
                    continue;
                };
                let host = page.domain().unwrap();
                if host == self.host || host == site || host.starts_with("www.staging.") {
                    continue;
                }
                let official = host.ends_with(&format!(".{site}"));
                let compact: String = line
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                let same_name = compact.contains(&label.replace('-', ""));
                let relevant = self.query.as_ref().is_some_and(|query| {
                    let lower = line.to_lowercase();
                    query
                        .split_whitespace()
                        .filter(|w| w.len() >= 4 && lower.contains(&w.to_lowercase()))
                        .take(2)
                        .count()
                        >= 2
                });
                if !official && !same_name && !relevant {
                    continue;
                }
                let mut rank = if official || same_name { 1 } else { 2 };
                if self.releases && official {
                    // Search engines often index only an older release. Read the
                    // public parent index instead of treating its version as current.
                    if let Some(dir) = ["/release/", "/releases/"]
                        .into_iter()
                        .find(|p| page.path().starts_with(p))
                    {
                        page.set_path(dir);
                        rank = 0;
                    }
                }
                if self.releases && page.path() == "/" {
                    rank += 3;
                }
                ranked.push((rank, page.to_string()));
            }
            ranked.sort_by_key(|item| item.0);
            for (_, page) in ranked {
                if !self.candidates.contains(&page) {
                    self.candidates.push_back(page);
                }
            }
            self.next_page();
        } else if args.first().is_some_and(|a| a == "navigate") {
            self.pending = Some(("browser".into(), vec!["snapshot".into()]));
        } else if let Some(page) = result.lines().nth(1).and_then(public_url) {
            if self.releases
                && result
                    .lines()
                    .nth(2)
                    .is_some_and(|s| s.starts_with("Index of "))
            {
                if let Some(child) = latest_directory(&page, result) {
                    self.candidates.push_front(child);
                    self.next_page();
                    return;
                }
            }
            if page.domain() != Some(self.host.as_str()) {
                self.source = Some(page.to_string());
            }
        }
    }
}

fn latest_directory(page: &Url, text: &str) -> Option<String> {
    let label = page
        .domain()?
        .strip_prefix("download.")
        .unwrap_or(page.domain()?)
        .split('.')
        .next()?;
    text.lines()
        .filter_map(|line| {
            let child = line.split_whitespace().next()?.strip_suffix('/')?;
            let digits = child.to_ascii_lowercase();
            let digits = digits
                .strip_prefix(label)
                .unwrap_or(&digits)
                .trim_start_matches(['-', '_', 'v']);
            let parts = digits
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            if !(2..=4).contains(&parts.len()) || child.contains(['/', ':']) {
                return None;
            }
            Some((parts, page.join(&format!("{child}/")).ok()?.to_string()))
        })
        .max()
        .map(|(_, url)| url)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_with_separator_keeps_relevant_homepage() {
        let mut r = Recovery::default();
        r.start("https://alphabooks.test", false);
        r.take(5).unwrap();
        r.observe(true,"web_search",&[],true,"1. Unrelated | https://other.test/blog | text\n2. Products | Alpha Books | https://alpha.books.test/ | catalogue");
        assert_eq!(r.take(3).unwrap().1[1], "https://alpha.books.test/");
        r.observe(true, "browser", &[], false, "");
        assert!(r.take(2).is_none());
    }
    #[test]
    fn denied_download_reads_index_then_highest_stable_series() {
        let mut r = Recovery::default();
        r.start("https://www.example.org/download", true);
        assert_eq!(r.take(6).unwrap().0, "web_search");
        r.observe(true,"web_search",&[],true,"1. Official | https://www.example.org/download/ | denied\n2. Old | https://download.example.org/release/Example1.2/ | ...");
        let (_, a) = r.take(5).unwrap();
        assert_eq!(a[1], "https://download.example.org/release/");
        r.observe(true, "browser", &a, true, "");
        let (_, b) = r.take(4).unwrap();
        r.observe(true,"browser",&b,true,"[browser] Snapshot\nhttps://download.example.org/release/\nIndex of /release/\nExample1.9/\nExample1.12/\nExample2.0-beta/\nOther9.9/");
        assert_eq!(
            r.take(3).unwrap().1[1],
            "https://download.example.org/release/Example1.12/"
        );
    }
    #[test]
    fn skips_blocked_host_and_unsafe_results_and_bounds_attempts() {
        let mut r = Recovery::default();
        r.start("https://www.example.org/news", false);
        r.take(5).unwrap();
        r.observe(true,"web_search",&[],true,"1 | https://www.example.org/ | text\n2 | https://127.0.0.1/ | text\n3 | https://foo.test/a.exe | text\n4 | https://docs.example.org/story | text\n5 | https://other.test/story | Example news");
        assert_eq!(r.take(4).unwrap().1[1], "https://docs.example.org/story");
        r.observe(true, "browser", &[], false, "");
        assert_eq!(r.take(2).unwrap().1[1], "https://other.test/story");
        r.observe(true, "browser", &[], false, "");
        assert!(r.take(10).is_none());
        assert!(denied("[browser] HTTP 429 at ..."));
        assert!(!denied("[browser] HTTP 404 at ..."));
    }
}

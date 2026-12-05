//! Names from online databases: TMDB when an API key is set (any language), otherwise TVmaze
//! (no key; series only, English titles). A failed lookup is never fatal: the names from the
//! release are used instead.

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::release::LANGUAGES;

pub const TVMAZE_URL: &str = "https://api.tvmaze.com";
pub const TMDB_URL: &str = "https://api.themoviedb.org";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Episode {
    pub title: Option<String>,
    pub airdate: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Title {
    pub name: String,
    pub year: Option<u32>,
}

#[derive(Clone, Copy)]
enum Show {
    Tvmaze(u64),
    Tmdb(u64),
}

/// Search name, year, language.
type ShowKey = (String, Option<u32>, String);

pub struct Lookup<'a> {
    client: &'a reqwest::Client,
    tvmaze: &'a str,
    tmdb: &'a str,
    tmdb_key: Option<&'a str>,
    /// One per run: a package of 10 episodes searches the show once.
    shows: HashMap<ShowKey, Option<(Show, Title)>>,
    /// Failed calls, for the package log. A Mutex: `get` takes `&self` across awaits.
    problems: std::sync::Mutex<Vec<String>>,
}

impl<'a> Lookup<'a> {
    pub fn new(
        client: &'a reqwest::Client,
        tvmaze: &'a str,
        tmdb: &'a str,
        tmdb_key: Option<&'a str>,
    ) -> Self {
        Self {
            client,
            tvmaze,
            tmdb,
            tmdb_key: tmdb_key.filter(|k| !k.trim().is_empty()),
            shows: HashMap::new(),
            problems: Default::default(),
        }
    }

    /// What went wrong so far, once per kind of failure; empties the list.
    pub fn problems(&self) -> Vec<String> {
        std::mem::take(&mut *self.problems.lock().unwrap())
    }

    fn problem(&self, msg: String) {
        tracing::warn!("{msg}");
        let mut p = self.problems.lock().unwrap();
        if !p.contains(&msg) {
            p.push(msg);
        }
    }

    async fn get<T: DeserializeOwned>(&self, url: &str, query: &[(&str, String)]) -> Option<T> {
        let mut req = self
            .client
            .get(url)
            .query(query)
            .timeout(Duration::from_secs(15));
        if url.starts_with(self.tmdb)
            && let Some(key) = self.tmdb_key
        {
            // v4 read access tokens are JWTs; v3 keys go into the query.
            req = if key.starts_with("eyJ") {
                req.bearer_auth(key)
            } else {
                req.query(&[("api_key", key)])
            };
        }
        let res = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) if r.status() == reqwest::StatusCode::NOT_FOUND => return None,
            // The path only: the query may hold the API key.
            Ok(r) => {
                self.problem(format!("name lookup at {url} failed: HTTP {}", r.status()));
                return None;
            }
            Err(e) => {
                self.problem(format!("name lookup at {url} failed: {}", e.without_url()));
                return None;
            }
        };
        res.json().await.ok()
    }

    /// The show as the database names it, in `lang` where the database has it.
    pub async fn show(&mut self, name: &str, year: Option<u32>, lang: &str) -> Option<Title> {
        self.find_show(name, year, lang).await.map(|(_, t)| t)
    }

    async fn find_show(
        &mut self,
        name: &str,
        year: Option<u32>,
        lang: &str,
    ) -> Option<(Show, Title)> {
        let key = (name.to_lowercase(), year, lang.to_string());
        if let Some(hit) = self.shows.get(&key) {
            return hit.clone();
        }
        let mut hit = None;
        if self.tmdb_key.is_some() {
            hit = self.tmdb_show(name, year, lang).await;
        }
        if hit.is_none() {
            hit = self.tvmaze_show(name, year, lang).await;
        }
        self.shows.insert(key, hit.clone());
        hit
    }

    async fn tmdb_show(&self, name: &str, year: Option<u32>, lang: &str) -> Option<(Show, Title)> {
        #[derive(Deserialize)]
        struct Page {
            results: Vec<Hit>,
        }
        #[derive(Deserialize)]
        struct Hit {
            id: u64,
            name: String,
            first_air_date: Option<String>,
        }
        let mut q = vec![("query", name.to_string()), ("language", lang.to_string())];
        if let Some(y) = year {
            q.push(("first_air_date_year", y.to_string()));
        }
        let page: Page = self.get(&format!("{}/3/search/tv", self.tmdb), &q).await?;
        let hit = page.results.into_iter().next()?;
        Some((
            Show::Tmdb(hit.id),
            Title {
                name: hit.name,
                year: year_of(hit.first_air_date.as_deref()),
            },
        ))
    }

    async fn tvmaze_show(
        &self,
        name: &str,
        year: Option<u32>,
        lang: &str,
    ) -> Option<(Show, Title)> {
        #[derive(Deserialize)]
        struct Hit {
            show: TvShow,
        }
        #[derive(Deserialize)]
        struct TvShow {
            id: u64,
            name: String,
            language: Option<String>,
            premiered: Option<String>,
        }
        let hits: Vec<Hit> = self
            .get(
                &format!("{}/search/shows", self.tvmaze),
                &[("q", name.to_string())],
            )
            .await?;
        let show = match year {
            Some(y) => hits
                .into_iter()
                .map(|h| h.show)
                .find(|s| year_of(s.premiered.as_deref()) == Some(y))?,
            None => hits.into_iter().next()?.show,
        };
        // TVmaze names shows in their original language; in another language the release's own
        // name is the better one.
        let show_lang = show
            .language
            .as_deref()
            .and_then(|l| LANGUAGES.iter().find(|(_, n)| *n == l))
            .map(|(c, _)| *c);
        let name = if show_lang == Some(lang) {
            show.name
        } else {
            name.to_string()
        };
        Some((
            Show::Tvmaze(show.id),
            Title {
                name,
                year: year_of(show.premiered.as_deref()),
            },
        ))
    }

    pub async fn episode(
        &mut self,
        name: &str,
        year: Option<u32>,
        lang: &str,
        season: u32,
        number: u32,
    ) -> Episode {
        let Some((show, _)) = self.find_show(name, year, lang).await else {
            return Episode::default();
        };
        #[derive(Deserialize)]
        struct Ep {
            name: Option<String>,
            #[serde(alias = "air_date")]
            airdate: Option<String>,
        }
        let ep: Option<Ep> = match show {
            Show::Tmdb(id) => {
                let url = format!("{}/3/tv/{id}/season/{season}/episode/{number}", self.tmdb);
                self.get(&url, &[("language", lang.to_string())]).await
            }
            Show::Tvmaze(id) => {
                let url = format!("{}/shows/{id}/episodebynumber", self.tvmaze);
                let q = [
                    ("season", season.to_string()),
                    ("number", number.to_string()),
                ];
                self.get(&url, &q).await
            }
        };
        let Some(ep) = ep else {
            return Episode::default();
        };
        Episode {
            title: ep.name.filter(|n| !n.trim().is_empty()),
            airdate: ep.airdate.filter(|d| !d.is_empty()),
        }
    }

    /// Movies need TMDB; without a key the release's own title is kept.
    pub async fn movie(&self, title: &str, year: Option<u32>, lang: &str) -> Option<Title> {
        self.tmdb_key?;
        #[derive(Deserialize)]
        struct Page {
            results: Vec<Hit>,
        }
        #[derive(Deserialize)]
        struct Hit {
            title: String,
            release_date: Option<String>,
        }
        let mut q = vec![("query", title.to_string()), ("language", lang.to_string())];
        if let Some(y) = year {
            q.push(("year", y.to_string()));
        }
        let page: Page = self
            .get(&format!("{}/3/search/movie", self.tmdb), &q)
            .await?;
        let hit = page.results.into_iter().next()?;
        Some(Title {
            name: hit.title,
            year: year_of(hit.release_date.as_deref()).or(year),
        })
    }
}

fn year_of(date: Option<&str>) -> Option<u32> {
    date?.get(..4)?.parse().ok()
}

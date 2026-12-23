use crate::config::AppConfig;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, COOKIE, REFERER, USER_AGENT};
use reqwest::Client;
use std::time::Duration;

#[derive(Clone)]
pub struct HttpEngine {
    client: Client,
    cfg: AppConfig,
}

impl HttpEngine {
    pub fn new(cfg: AppConfig) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(20))
            .cookie_store(true)
            .build()
            .expect("Failed to build HTTP client");
        Self { client, cfg }
    }

    pub fn update_config(&mut self, cfg: AppConfig) {
        self.cfg = cfg;
    }

    pub fn config(&self) -> &AppConfig {
        &self.cfg
    }

    pub fn headers_for(&self, site_key: &str, referer: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        let ua = self
            .cfg
            .site_cookies
            .get(site_key)
            .map(|s| s.user_agent.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.cfg.default_user_agent);

        if let Ok(v) = HeaderValue::from_str(ua) {
            h.insert(USER_AGENT, v);
        }
        if let Ok(v) = HeaderValue::from_str(referer) {
            h.insert(REFERER, v);
        }
        h.insert(
            ACCEPT,
            HeaderValue::from_static("image/avif,image/webp,image/*,application/json,text/html,*/*;q=0.8"),
        );
        h.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9,id;q=0.8"));

        if let Some(sc) = self.cfg.site_cookies.get(site_key) {
            if !sc.cookie_header.trim().is_empty() {
                if let Ok(v) = HeaderValue::from_str(sc.cookie_header.trim()) {
                    h.insert(COOKIE, v);
                }
            }
        }
        h
    }

    pub async fn get_text(&self, site_key: &str, url: &str, referer: &str) -> Result<String, String> {
        let mut attempts = 0u8;
        loop {
            attempts += 1;
            let resp = self
                .client
                .get(url)
                .headers(self.headers_for(site_key, referer))
                .send()
                .await
                .map_err(|e| format!("Network error: {}", e))?;

            let status = resp.status();
            if status.as_u16() == 429 && attempts < 3 {
                tokio::time::sleep(Duration::from_millis(1200 * attempts as u64)).await;
                continue;
            }
            if status.as_u16() == 403 || status.as_u16() == 405 {
                return Err(format!(
                    "HTTP {} di {}. Coba masukkan cookie cf_clearance & User-Agent dari Edge di menu Pengaturan.",
                    status.as_u16(),
                    site_key
                ));
            }
            if !status.is_success() {
                return Err(format!("HTTP {} saat mengakses {}", status.as_u16(), site_key));
            }

            return resp.text().await.map_err(|e| format!("Read error: {}", e));
        }
    }

    pub async fn get_bytes(&self, site_key: &str, url: &str, referer: &str) -> Result<Vec<u8>, String> {
        let resp = self
            .client
            .get(url)
            .headers(self.headers_for(site_key, referer))
            .send()
            .await
            .map_err(|e| format!("Network error: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status().as_u16()));
        }

        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("Read bytes error: {}", e))
    }

    pub async fn post_form_cookies(
        &self,
        site_key: &str,
        url: &str,
        referer: &str,
        body: String,
    ) -> Result<String, String> {
        let mut headers = self.headers_for(site_key, referer);
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );

        let resp = self
            .client
            .post(url)
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Network error saat login: {}", e))?;

        let status = resp.status();
        let mut cookies = Vec::new();
        for val in resp.headers().get_all(reqwest::header::SET_COOKIE).iter() {
            if let Ok(s) = val.to_str() {
                if let Some(pair) = s.split(';').next() {
                    let trimmed = pair.trim();
                    if !trimmed.is_empty() {
                        cookies.push(trimmed.to_string());
                    }
                }
            }
        }

        if !status.is_success() && !status.is_redirection() {
            return Err(format!("Login gagal: HTTP {}", status.as_u16()));
        }

        Ok(cookies.join("; "))
    }
}

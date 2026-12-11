//! Drive signup through the browser proof and continuation flow.
use crate::browser_session_client::{
    check_status, no_authenticated_cookie, safe_json, BrowserSession,
};
use anyhow::ensure;
use reqwest::{Client, Method, StatusCode};
use serde_json::json;

pub async fn register(
    client: Client,
    base: &str,
    email: &str,
    username: &str,
) -> anyhow::Result<()> {
    let mut browser = BrowserSession::new(client, base)?;
    let response = browser
        .signed(Method::POST, "signup")
        .await?
        .json(&json!({"email": email, "password": "Queue-Signup-Password1a!"}))
        .send()
        .await?;
    check_status(
        &response,
        StatusCode::ACCEPTED,
        "start browser registration",
    )?;
    no_authenticated_cookie(&response)?;
    browser.remember_cookies(&response)?;
    ensure!(safe_json(response).await?["state"] == "username_required");

    let response = browser
        .signed(Method::POST, "signup/complete")
        .await?
        .json(&json!({"username": username}))
        .send()
        .await?;
    check_status(
        &response,
        StatusCode::ACCEPTED,
        "complete browser registration",
    )?;
    no_authenticated_cookie(&response)?;
    ensure!(safe_json(response).await?["state"] == "verification_required");
    Ok(())
}

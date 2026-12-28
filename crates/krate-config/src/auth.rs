//! Validation of the `auth` block (Go internal/config/auth.go).

use std::sync::LazyLock;

use regex::Regex;

use crate::gotype::Any;
use crate::json::go_quote;
use crate::model::{AuthConfig, AuthProvider};

const PASSKEY_ALGORITHMS: &[&str] = &[
    "ES256",
    "EdDSA",
    "RS256",
    "ML-DSA-44",
    "ML-DSA-65",
    "ML-DSA-87",
];

/// The provider ids @krate/auth ships.
pub const AUTH_KNOWN_PROVIDERS: &[&str] = &[
    "42-school",
    "apple",
    "asgardeo",
    "atlassian",
    "auth0",
    "authentik",
    "azure-ad-b2c",
    "bitbucket",
    "box",
    "cognito",
    "coinbase",
    "descope",
    "discord",
    "dribbble",
    "dropbox",
    "duende-identityserver6",
    "facebook",
    "fusionauth",
    "github",
    "gitlab",
    "google",
    "hubspot",
    "huggingface",
    "kakao",
    "keycloak",
    "kinde",
    "line",
    "linkedin",
    "logto",
    "mastodon",
    "mattermost",
    "microsoft-entra-id",
    "naver",
    "netlify",
    "notion",
    "okta",
    "onelogin",
    "orcid",
    "osu",
    "patreon",
    "pinterest",
    "reddit",
    "roblox",
    "salesforce",
    "slack",
    "spotify",
    "strava",
    "twitch",
    "twitter",
    "webex",
    "wikimedia",
    "workos",
    "yandex",
    "zitadel",
    "zoho",
    "zoom",
    "credentials",
    "email",
    "resend",
    "passkey",
];

const PROVIDER_TYPES: &[&str] = &["oauth", "oidc", "credentials", "email", "passkey"];

const SECRET_KEYS: &[&str] = &[
    "clientsecret",
    "secret",
    "password",
    "apikey",
    "privatekey",
    "token",
    "accesstoken",
    "authsecret",
];

static ID_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_-]*$").expect("regex"));

fn one_of(v: &str, allowed: &[&str]) -> bool {
    v.is_empty() || allowed.contains(&v)
}

fn find_secret_key(v: &Any, path: &str) -> Option<String> {
    match v {
        Any::Object(m) => {
            for (k, item) in m {
                let p = format!("{path}.{k}");
                if SECRET_KEYS.contains(&k.to_lowercase().as_str()) {
                    return Some(p);
                }
                if let Some(found) = find_secret_key(item, &p) {
                    return Some(found);
                }
            }
            None
        }
        Any::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                if let Some(found) = find_secret_key(item, &format!("{path}[{i}]")) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

impl AuthConfig {
    /// Whether authentication is on.
    pub fn active(&self) -> bool {
        if let Some(e) = self.enabled {
            return e;
        }
        !self.providers.is_empty() || self.two_factor.enabled || self.passkeys.enabled
    }

    /// The block as the JSON `@krate/auth` reads; None when it sets nothing
    /// (Go's Declared and RuntimeJSON).
    pub fn runtime_json(&self) -> Option<String> {
        (*self != AuthConfig::default())
            .then(|| crate::json::marshal(&crate::gotype::GoType::encode(self)))
    }

    pub fn base_path_or_default(&self) -> &str {
        if self.base_path.is_empty() {
            "/api/auth"
        } else {
            &self.base_path
        }
    }

    pub fn strategy_or_default(&self) -> &str {
        if !self.session.strategy.is_empty() {
            return &self.session.strategy;
        }
        if !self.adapter.dialect.is_empty() {
            return "database";
        }
        "jwt"
    }

    pub fn max_age_or_default(&self) -> i64 {
        if self.session.max_age > 0 {
            self.session.max_age
        } else {
            30 * 24 * 60 * 60
        }
    }

    pub fn needs_adapter(&self) -> bool {
        self.strategy_or_default() == "database" || self.two_factor.enabled || self.passkeys.enabled
    }

    pub fn provider_enabled(p: &AuthProvider) -> bool {
        p.enabled.unwrap_or(true)
    }

    pub(crate) fn validate(&self) -> Result<Vec<String>, String> {
        let mut warnings = Vec::new();
        let bp = &self.base_path;
        if !bp.is_empty() {
            if !bp.starts_with('/') || bp.contains("://") {
                return Err(format!(
                    "auth.basePath must be a path starting with / (e.g. \"/api/auth\"), got {}",
                    go_quote(bp)
                ));
            }
            if bp != "/" && bp.ends_with('/') {
                return Err(format!(
                    "auth.basePath must not end with /, got {}",
                    go_quote(bp)
                ));
            }
        }
        if !one_of(&self.session.strategy, &["jwt", "database"]) {
            return Err(format!(
                "auth.session.strategy must be \"jwt\" or \"database\", got {}",
                go_quote(&self.session.strategy)
            ));
        }
        if self.session.max_age < 0 || self.session.update_age < 0 {
            return Err(
                "auth.session.maxAge and auth.session.updateAge must be >= 0 seconds".into(),
            );
        }
        if self.session.update_age > 0
            && self.session.max_age > 0
            && self.session.update_age > self.session.max_age
        {
            warnings.push(
                "auth.session.updateAge is larger than maxAge, so the session is never extended"
                    .to_string(),
            );
        }
        if !one_of(&self.adapter.dialect, &["sqlite", "postgres", "mysql"]) {
            return Err(format!(
                "auth.adapter.dialect must be \"sqlite\", \"postgres\" or \"mysql\", got {}",
                go_quote(&self.adapter.dialect)
            ));
        }
        for (k, _) in self.adapter.tables.iter() {
            if !matches!(
                k.as_str(),
                "users"
                    | "accounts"
                    | "sessions"
                    | "verificationTokens"
                    | "authenticators"
                    | "twoFactors"
            ) {
                return Err(format!(
                    "auth.adapter.tables.{k} is not a known table (users, accounts, sessions, verificationTokens, authenticators, twoFactors)"
                ));
            }
        }
        if self.needs_adapter() && self.adapter.dialect.is_empty() {
            if self.session.strategy == "database" {
                return Err("auth.session.strategy \"database\" needs auth.adapter.dialect (sqlite, postgres or mysql)".into());
            } else if self.two_factor.enabled {
                return Err(
                    "auth.twoFactor needs auth.adapter.dialect to store secrets and backup codes"
                        .into(),
                );
            } else {
                return Err("auth.passkeys needs auth.adapter.dialect to store credentials".into());
            }
        }
        if !matches!(
            self.cookies.same_site.as_str(),
            "" | "lax" | "strict" | "none"
        ) {
            return Err(format!(
                "auth.cookies.sameSite must be \"lax\", \"strict\" or \"none\", got {}",
                go_quote(&self.cookies.same_site)
            ));
        }
        if self.cookies.same_site == "none" && self.cookies.secure == Some(false) {
            return Err("auth.cookies.sameSite \"none\" requires secure cookies; browsers drop the cookie otherwise".into());
        }
        if self.cookies.prefix.contains([' ', ';', '=', ',', '\t']) {
            return Err(format!(
                "auth.cookies.prefix {} contains characters that are not valid in a cookie name",
                go_quote(&self.cookies.prefix)
            ));
        }

        let mut seen = std::collections::HashSet::new();
        for (i, p) in self.providers.iter().enumerate() {
            let at = format!("auth.providers[{i}]");
            if p.id.is_empty() {
                return Err(format!("{at} needs an id"));
            }
            if !ID_PATTERN.is_match(&p.id) {
                return Err(format!(
                    "{at} id {} must be lowercase letters, digits, - or _",
                    go_quote(&p.id)
                ));
            }
            if !seen.insert(p.id.clone()) {
                return Err(format!("{at} id {} is listed twice", go_quote(&p.id)));
            }
            if !p.type_.is_empty() && !PROVIDER_TYPES.contains(&p.type_.as_str()) {
                return Err(format!(
                    "{at} type must be one of oauth, oidc, credentials, email, passkey, got {}",
                    go_quote(&p.type_)
                ));
            }
            if p.type_.is_empty() && !AUTH_KNOWN_PROVIDERS.contains(&p.id.as_str()) {
                warnings.push(format!(
                    "{at} id {} is not a built-in provider; set type to \"oauth\" or \"oidc\" with endpoints in options",
                    go_quote(&p.id)
                ));
            }
            let opts = match &p.options.0 {
                Some(m) => Any::Object(m.clone()),
                None => Any::Null,
            };
            if let Some(found) = find_secret_key(&opts, &format!("{at}.options")) {
                return Err(format!(
                    "{at}: {found} would put a secret in the compiled bundle; set it with an environment variable such as AUTH_{}_SECRET instead",
                    p.id.replace('-', "_").to_uppercase()
                ));
            }
        }

        let tf = &self.two_factor;
        if tf.digits != 0 && (tf.digits < 6 || tf.digits > 8) {
            return Err(format!(
                "auth.twoFactor.digits must be 6, 7 or 8, got {}",
                tf.digits
            ));
        }
        if tf.period < 0 || tf.window < 0 || tf.window > 10 {
            return Err(
                "auth.twoFactor.period must be > 0 seconds and window between 0 and 10".into(),
            );
        }
        if !one_of(&tf.algorithm.to_uppercase(), &["SHA1", "SHA256", "SHA512"]) {
            return Err(format!(
                "auth.twoFactor.algorithm must be SHA1, SHA256 or SHA512, got {}",
                go_quote(&tf.algorithm)
            ));
        }
        if tf.backup_codes < 0 || tf.backup_codes > 32 {
            return Err(format!(
                "auth.twoFactor.backupCodes must be between 0 and 32, got {}",
                tf.backup_codes
            ));
        }
        if tf.required && !tf.enabled {
            warnings.push(
                "auth.twoFactor.required has no effect while auth.twoFactor.enabled is false"
                    .to_string(),
            );
        }

        let pk = &self.passkeys;
        if !one_of(
            &pk.user_verification,
            &["required", "preferred", "discouraged"],
        ) {
            return Err(format!(
                "auth.passkeys.userVerification must be required, preferred or discouraged, got {}",
                go_quote(&pk.user_verification)
            ));
        }
        if !one_of(&pk.resident_key, &["required", "preferred", "discouraged"]) {
            return Err(format!(
                "auth.passkeys.residentKey must be required, preferred or discouraged, got {}",
                go_quote(&pk.resident_key)
            ));
        }
        if !one_of(
            &pk.attestation,
            &["none", "indirect", "direct", "enterprise"],
        ) {
            return Err(format!(
                "auth.passkeys.attestation must be none, indirect, direct or enterprise, got {}",
                go_quote(&pk.attestation)
            ));
        }
        if pk.rp_id.contains("://") || pk.rp_id.contains('/') || pk.rp_id.contains(':') {
            return Err(format!(
                "auth.passkeys.rpId must be a bare domain such as \"example.com\", got {}",
                go_quote(&pk.rp_id)
            ));
        }
        for o in &pk.origins {
            if !o.starts_with("https://")
                && !o.starts_with("http://localhost")
                && !o.starts_with("http://127.0.0.1")
            {
                return Err(format!(
                    "auth.passkeys.origins entry {} must be an https:// origin (http is allowed for localhost only)",
                    go_quote(o)
                ));
            }
        }
        if pk.timeout < 0 {
            return Err("auth.passkeys.timeout must be >= 0 milliseconds".into());
        }
        if !pk.algorithms.is_nil() {
            if pk.algorithms.is_empty() {
                return Err(format!(
                    "auth.passkeys.algorithms must list at least one of {}",
                    PASSKEY_ALGORITHMS.join(", ")
                ));
            }
            let mut seen = std::collections::HashSet::new();
            for alg in pk.algorithms.iter() {
                if !PASSKEY_ALGORITHMS.contains(&alg.as_str()) {
                    return Err(format!(
                        "auth.passkeys.algorithms entry must be one of {}, got {}",
                        PASSKEY_ALGORITHMS.join(", "),
                        go_quote(alg)
                    ));
                }
                if !seen.insert(alg.clone()) {
                    return Err(format!(
                        "auth.passkeys.algorithms lists {} twice",
                        go_quote(alg)
                    ));
                }
            }
        }

        for (i, r) in self.protect.iter().enumerate() {
            if !r.source.starts_with('/') {
                return Err(format!(
                    "auth.protect[{i}].source must start with /, got {}",
                    go_quote(&r.source)
                ));
            }
            if !r.redirect.is_empty() && !r.redirect.starts_with('/') {
                return Err(format!(
                    "auth.protect[{i}].redirect must be a path starting with /, got {}",
                    go_quote(&r.redirect)
                ));
            }
            if r.status != 0 && r.status != 401 && r.status != 403 && r.status != 404 {
                return Err(format!(
                    "auth.protect[{i}].status must be 401, 403 or 404, got {}",
                    r.status
                ));
            }
            if !r.redirect.is_empty() && r.status != 0 {
                warnings.push(format!(
                    "auth.protect[{i}] sets both redirect and status; redirect wins for page requests"
                ));
            }
        }
        if self.rate_limit.max < 0 || self.rate_limit.window < 0 {
            return Err("auth.rateLimit.max and auth.rateLimit.window must be >= 0".into());
        }
        for p in [&self.redirects.signed_in, &self.redirects.signed_out] {
            if !p.is_empty() && !p.starts_with('/') {
                return Err(format!(
                    "auth.redirects values must be paths starting with /, got {}",
                    go_quote(p)
                ));
            }
        }
        Ok(warnings)
    }
}

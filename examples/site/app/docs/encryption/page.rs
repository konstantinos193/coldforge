use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new().title("Security and HTTPS · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("https", "HTTPS and post-quantum key exchange"),
    ("headers", "Headers and the CSP nonce"),
    ("forms", "Forms and cookies"),
    ("limits", "Limits"),
];

const TLS: &str = r#"# Cargo.toml
coldforge = { version = "0.0.8", features = ["tls"] }

# at run time
COLDFORGE_TLS_CERT=/etc/certs/fullchain.pem
COLDFORGE_TLS_KEY=/etc/certs/key.pem"#;

const NONCE: &str = r#"#[page]
fn page(nonce: CspNonce) -> View {
    view! { <script nonce={nonce.as_str()}>"console.log('allowed')"</script> }
}"#;

const LIMITS: &str = r#"[rate_limit]
action_burst = 20          # posts a visitor may send at once
action_per_second = 1.0
handler_burst = 0          # route.rs handlers: 0 is no limit"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Going to production" title="Security and HTTPS" toc={TOC}
            prev={Some((Route::DocsConfiguration, "Configuration"))}
            next={Some((Route::DocsDeploying, "Deploying"))}>
            <p class="lede">
                "The defaults are the safe ones: every response carries security headers, every "
                "form a CSRF token, and every value " <code>"view!"</code> " writes is escaped."
            </p>

            <h2 id="https">"HTTPS and post-quantum key exchange"</h2>
            <p>
                "Behind a proxy that ends TLS, Coldforge serves plain HTTP. To serve HTTPS "
                "itself, enable the " <code>"tls"</code> " feature and point it at a certificate. "
                "It uses rustls and accepts the hybrid " <code>"X25519MLKEM768"</code>
                " key exchange that current browsers choose, so recorded traffic stays private "
                "against a future quantum computer. Renewed certificates are picked up within a "
                "minute, or at once on " <code>"SIGHUP"</code> ", without a restart."
            </p>
            <Code lang={Lang::Shell} code={TLS} />

            <h2 id="headers">"Headers and the CSP nonce"</h2>
            <p>
                "Every response has a " <code>"Content-Security-Policy"</code> " with a fresh "
                "nonce, " <code>"X-Content-Type-Options: nosniff"</code> ", "
                <code>"X-Frame-Options"</code> ", " <code>"Referrer-Policy"</code>
                ", and HSTS over HTTPS. Take " <code>"CspNonce"</code>
                " for your own inline scripts."
            </p>
            <Code code={NONCE} />

            <h2 id="forms">"Forms and cookies"</h2>
            <ul>
                <li>
                    "Actions check a signed CSRF token and refuse posts the browser marks "
                    "cross-site. " <code>"session.renew()"</code> " on sign-in gives a new token "
                    "and session id."
                </li>
                <li>
                    "Sessions are encrypted with XChaCha20-Poly1305. Over HTTPS the session and "
                    "CSRF cookies use the " <code>"__Host-"</code> " prefix, so a sibling "
                    "subdomain cannot plant them."
                </li>
                <li>
                    <code>"view!"</code> " escapes text and attributes, writes "
                    <code>"javascript:"</code> " URLs in dynamic links as blocked, and refuses "
                    "dynamic content inside " <code>"<script>"</code> " at compile time."
                </li>
            </ul>

            <h2 id="limits">"Limits"</h2>
            <p>
                "Connections must send their headers within 10 seconds and in 64 KiB. Actions "
                "are rate limited per visitor, and " <code>"route.rs"</code> " handlers can be "
                "too. Behind a proxy, set " <code>"COLDFORGE_TRUSTED_PROXIES"</code>
                " so limits see visitors rather than the proxy."
            </p>
            <Code lang={Lang::Toml} file="coldforge.toml" code={LIMITS} />
        </DocPage>
    }
}

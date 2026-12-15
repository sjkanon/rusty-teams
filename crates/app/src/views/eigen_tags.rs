//! Eigen wijziging (fork sjkanon/rusty-teams, branch `devel`): versie, update en tenant in de titelbalk.
//!
//! De eigen build heeft geen update-sleutel; bijwerken doet de timer van linux-scripts `rusty-teams/install.sh`.
//! Die zet nieuwe versies in `~/.local/opt/rusty-teams/<tag>` en de binary op `~/.local/share/rusty-teams/teams`.
//! Hier alleen tonen wat er speelt:
//! - "herstart → vX": de timer heeft al een nieuwere build gezet (lokaal gezien, zonder netwerk);
//! - "update vX": de fork heeft een nieuwere release dan wat geïnstalleerd is (GitHub, hooguit om de 6 uur).
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::theme;

const RELEASES: &str = "https://api.github.com/repos/sjkanon/rusty-teams/releases/latest";
const LOCAL_INTERVAL: Duration = Duration::from_secs(60);
const REMOTE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// Na een mislukte check (bv. offline bij de start) sneller opnieuw dan na een gelukte
const REMOTE_RETRY: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum EigenUpdate {
    #[default]
    Geen,
    Herstart(String),
    Beschikbaar(String),
}

struct Watch {
    start_inode: Option<u64>,
    /// Wanneer de volgende GitHub-check mag
    next_remote: Option<Instant>,
    remote: Option<String>,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch {
    start_inode: None,
    next_remote: None,
    remote: None,
});

/// Versie van deze build: de release-tag, of de crate-versie bij een build zonder tag.
pub fn version_label() -> &'static str {
    app_base::version::release_tag().unwrap_or(concat!("v", env!("CARGO_PKG_VERSION")))
}

fn parse(tag: &str) -> Option<(u64, u64, u64)> {
    let rest = tag.strip_prefix('v')?;
    if !rest.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let mut parts = rest.splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

fn newer(candidate: &str, than: &str) -> bool {
    matches!((parse(candidate), parse(than)), (Some(c), Some(t)) if c > t)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Tag waar `~/.local/opt/rusty-teams/current` naar wijst.
fn installed_tag() -> Option<String> {
    let link = std::fs::read_link(home()?.join(".local/opt/rusty-teams/current")).ok()?;
    let tag = link.file_name()?.to_str()?.to_owned();
    parse(&tag).map(|_| tag)
}

#[cfg(unix)]
fn binary_inode() -> Option<u64> {
    use std::os::unix::fs::MetadataExt as _;
    std::fs::metadata(home()?.join(".local/share/rusty-teams/teams"))
        .ok()
        .map(|meta| meta.ino())
}

#[cfg(not(unix))]
fn binary_inode() -> Option<u64> {
    None
}

/// Bij de start: onthoudt welk bestand er nu staat, zodat een vervanging (ook van dezelfde versie) opvalt.
pub fn remember_start() {
    let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
    // Alleen de eerste keer: een tweede venster mag een al vervangen binary niet als nieuw beginpunt nemen
    if watch.start_inode.is_none() {
        watch.start_inode = binary_inode();
    }
}

/// Nieuwste release-tag van de fork, of `None` bij een fout (dan later opnieuw).
fn fetch_latest() -> Option<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let tag = runtime.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("rusty-teams-eigen/", env!("CARGO_PKG_VERSION")))
            .build()
            .ok()?;
        let body = client
            .get(RELEASES)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .text()
            .await
            .ok()?;
        let json: serde_json::Value = serde_json::from_str(&body).ok()?;
        let tag = json.get("tag_name")?.as_str()?.to_owned();
        parse(&tag).map(|_| tag)
    });
    // Niet wachten op een DNS-opzoeking die blijft hangen (die loopt in een blocking-taak buiten de timeout)
    runtime.shutdown_background();
    tag
}

/// Kijkt (blokkerend, op een achtergrondthread) wat de update-tag moet zijn.
pub fn check() -> EigenUpdate {
    let running = version_label();
    let installed = installed_tag();
    let (start_inode, remote_due) = {
        let watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        let due = watch.next_remote.is_none_or(|next| Instant::now() >= next);
        (watch.start_inode, due)
    };
    if remote_due {
        let remote = fetch_latest();
        let mut watch = WATCH.lock().unwrap_or_else(|e| e.into_inner());
        let wait = if remote.is_some() {
            REMOTE_INTERVAL
        } else {
            REMOTE_RETRY
        };
        watch.next_remote = Some(Instant::now() + wait);
        if remote.is_some() {
            watch.remote = remote;
        }
    }
    let replaced = start_inode.is_some() && binary_inode() != start_inode;
    match &installed {
        Some(tag) if newer(tag, running) || (replaced && tag == running) => {
            return EigenUpdate::Herstart(tag.clone());
        }
        _ => {}
    }
    let remote = WATCH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remote
        .clone();
    // Zonder installatie via install.sh (cargo run, andere installatie) valt er niets bij te werken
    let Some(base) = installed.as_deref() else {
        return EigenUpdate::Geen;
    };
    match remote {
        Some(tag) if newer(&tag, base) && newer(&tag, running) => EigenUpdate::Beschikbaar(tag),
        _ => EigenUpdate::Geen,
    }
}

pub const POLL_INTERVAL: Duration = LOCAL_INTERVAL;

/// Naam van de tenant die het venster toont: de gast-org, anders de eigen org.
pub fn tenant_name(orgs: &app_base::orgs::Orgs) -> Option<String> {
    let org = orgs
        .active_guest()
        .or_else(|| orgs.list.iter().find(|org| !org.guest))?;
    let name = org.name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn pill(label: SharedString, color: Hsla) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .h(px(18.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(color.opacity(0.14))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color)
        .child(label)
}

pub fn version_pill() -> Div {
    pill(version_label().into(), theme::text().opacity(0.7))
}

pub fn tenant_pill(name: String) -> AnyElement {
    pill(name.into(), theme::accent_text()).into_any_element()
}

pub fn update_pill(update: &EigenUpdate) -> Option<AnyElement> {
    let label = match update {
        EigenUpdate::Geen => return None,
        EigenUpdate::Herstart(tag) => format!("herstart → {tag}"),
        EigenUpdate::Beschikbaar(tag) => format!("update {tag}"),
    };
    Some(pill(label.into(), theme::amber()).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{newer, parse};

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("v0.10.0", "v0.9.0"));
        assert!(!newer("v0.9.0", "v0.9.0"));
        assert!(!newer("v0.9.0-nightly.1", "v0.8.0"));
        assert!(!newer("rommel", "v0.1.0"));
        assert!(parse("v1.2.+3").is_none());
    }
}

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::Mutex;

const SHORT_ID: &str = "0123456789abcdef";
const XHTTP_PATH: &str = "/iris";

type Failure = (StatusCode, String);
type Api = std::result::Result<Json<serde_json::Value>, Failure>;
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Serialize, Deserialize)]
struct Node {
    id: String,
    address: String,
    entry: bool,
    exit: bool,
    enabled: bool,
    key: String,
    #[serde(default)]
    reality_pub: Option<String>,
    /// Country code (ISO 3166-1 alpha-2, lowercase): flag and name in subscription labels.
    #[serde(default)]
    country: Option<String>,
}

const COUNTRY_NAMES: &[(&str, &str)] = &[
    ("ru", "Россия"),
    ("pl", "Польша"),
    ("nl", "Нидерланды"),
    ("de", "Германия"),
    ("fi", "Финляндия"),
    ("fr", "Франция"),
    ("gb", "Великобритания"),
    ("us", "США"),
    ("tr", "Турция"),
    ("kz", "Казахстан"),
    ("se", "Швеция"),
    ("ch", "Швейцария"),
    ("ee", "Эстония"),
    ("lv", "Латвия"),
    ("lt", "Литва"),
    ("at", "Австрия"),
    ("cz", "Чехия"),
    ("no", "Норвегия"),
    ("dk", "Дания"),
    ("it", "Италия"),
    ("es", "Испания"),
    ("jp", "Япония"),
    ("sg", "Сингапур"),
    ("ca", "Канада"),
    ("hk", "Гонконг"),
    ("rs", "Сербия"),
    ("ge", "Грузия"),
    ("am", "Армения"),
    ("ae", "ОАЭ"),
    ("md", "Молдова"),
];

fn country_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_lowercase();
    (code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase())).then_some(code)
}

/// Regional indicator flag from a two-letter country code.
fn flag_for(code: &str) -> String {
    code.chars()
        .filter_map(|c| u32::from(c).checked_sub(u32::from('a')))
        .filter(|i| *i < 26)
        .filter_map(|i| char::from_u32(0x1F1E6 + i))
        .collect()
}

fn country_title(code: &str) -> String {
    COUNTRY_NAMES
        .iter()
        .find(|(c, _)| *c == code)
        .map(|(_, name)| (*name).to_owned())
        .unwrap_or_else(|| code.to_ascii_uppercase())
}

fn titled(id: &str) -> String {
    let mut chars = id.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Subscription label: "🇳🇱 Нидерланды [ 1 ] | Tetta -> Delta".
fn chain_label(entry: &Node, exit: Option<&str>, index: Option<usize>) -> String {
    let mut chain = titled(&entry.id);
    if let Some(exit_id) = exit {
        chain = format!("{chain} -> {}", titled(exit_id));
    }
    match (&entry.country, index) {
        (Some(code), Some(i)) => format!(
            "{} {} [ {i} ] | {chain}",
            flag_for(code),
            country_title(code)
        ),
        _ => chain,
    }
}

/// Percent-encode a value for the `#fragment` of a vless:// link.
fn pct(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Clone, Serialize, Deserialize)]
struct User {
    name: String,
    uuid: String,
    route: Option<String>,
    enabled: bool,
    /// Per-entry exits: entry node id -> exit node id. Non-empty overrides `route`
    /// and limits the subscription to the listed entries.
    #[serde(default)]
    routes: BTreeMap<String, String>,
    /// Squad whose `routes` apply when the user has no own `routes`.
    #[serde(default)]
    squad: Option<String>,
}

/// Group of users with shared chains (entry node id -> exit node id).
#[derive(Clone, Serialize, Deserialize)]
struct Squad {
    name: String,
    #[serde(default)]
    routes: BTreeMap<String, String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    nodes: BTreeMap<String, Node>,
    #[serde(default)]
    users: BTreeMap<String, User>,
    #[serde(default)]
    squads: BTreeMap<String, Squad>,
}

impl Config {
    /// Chains that apply to a user: own `routes`, else the squad's `routes`; `None` = legacy `route`.
    fn effective_routes<'a>(&'a self, user: &'a User) -> Option<&'a BTreeMap<String, String>> {
        if !user.routes.is_empty() {
            return Some(&user.routes);
        }
        let squad = self.squads.get(user.squad.as_deref()?)?;
        (!squad.routes.is_empty()).then_some(&squad.routes)
    }

    /// Exit a user is forwarded to through `entry_id`, if that exit is enabled.
    fn user_via(&self, user: &User, entry_id: &str) -> Option<String> {
        let exit_id = match self.effective_routes(user) {
            Some(routes) => routes.get(entry_id).map(String::as_str),
            None => user.route.as_deref(),
        }?;
        self.nodes
            .get(exit_id)
            .is_some_and(|n| n.enabled && n.exit)
            .then(|| exit_id.to_owned())
    }

    /// Whether an entry node accepts this user: a routed subscription only opens its mapped entries.
    fn entry_has_user(&self, user: &User, entry_id: &str) -> bool {
        match self.effective_routes(user) {
            Some(routes) => routes.contains_key(entry_id),
            None => true,
        }
    }

    /// Whether an exit node accepts this user: a mapped exit is used by at least one entry.
    fn exit_has_user(&self, user: &User, exit_id: &str) -> bool {
        match self.effective_routes(user) {
            Some(routes) => routes.values().any(|r| r == exit_id),
            None => user.route.as_deref() == Some(exit_id),
        }
    }

    fn valid_routes(&self, routes: &BTreeMap<String, String>) -> std::result::Result<(), Failure> {
        for (entry, exit) in routes {
            valid_name(entry, "entry")?;
            valid_name(exit, "exit")?;
            if !self.nodes.get(entry).is_some_and(|n| n.enabled && n.entry) {
                return Err(fail("entry must be an enabled entry"));
            }
            if !self.nodes.get(exit).is_some_and(|n| n.enabled && n.exit) {
                return Err(fail("route must be an enabled exit"));
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct App {
    data: Arc<PathBuf>,
    admin: Arc<String>,
    state: Arc<Mutex<Config>>,
}

impl App {
    fn load(data: &std::path::Path) -> Config {
        fs::read(data.join("config.json"))
            .ok()
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self, config: &Config) -> Result {
        let dir = File::open(&*self.data)?;
        dir.lock()?;
        let tmp = format!(
            "{}/.config-{}.json",
            self.data.display(),
            std::process::id()
        );
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let out = (|| -> Result {
            file.write_all(&serde_json::to_vec(config)?)?;
            file.sync_all()?;
            fs::rename(&tmp, self.data.join("config.json"))?;
            dir.sync_all()?;
            Ok(())
        })();
        if out.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        out
    }
}

fn denied(app: &App, headers: &HeaderMap) -> std::result::Result<(), Failure> {
    let expected = format!("Bearer {}", app.admin);
    if headers.get("authorization").and_then(|h| h.to_str().ok()) == Some(expected.as_str()) {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "unauthorized".into()))
    }
}

fn fail(message: &str) -> Failure {
    (StatusCode::BAD_REQUEST, message.into())
}

fn valid_name(value: &str, what: &str) -> std::result::Result<(), Failure> {
    if value.is_empty()
        || value.len() > 63
        || !value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err(fail(&format!("invalid {what}")));
    }
    Ok(())
}

fn valid_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn json<T: Serialize>(value: T) -> Api {
    Ok(Json(
        serde_json::to_value(value).map_err(|e| fail(&e.to_string()))?,
    ))
}

async fn health() -> &'static str {
    "ok"
}

/// Admin view: nodes, users and the enabled exits that entries forward to.
async fn overview(State(app): State<App>, headers: HeaderMap) -> Api {
    denied(&app, &headers)?;
    let config = app.state.lock().await;
    let mut users: Vec<_> = config.users.values().collect();
    users.sort_by(|a, b| a.name.cmp(&b.name));
    let mut nodes: Vec<_> = config.nodes.values().collect();
    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    let mut squads: Vec<_> = config.squads.values().collect();
    squads.sort_by(|a, b| a.name.cmp(&b.name));
    json(serde_json::json!({"nodes": nodes, "users": users, "squads": squads}))
}

#[derive(Deserialize)]
struct NodeInput {
    id: String,
    address: String,
    entry: bool,
    exit: bool,
    key: String,
    #[serde(default)]
    country: Option<String>,
}

async fn create_node(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<NodeInput>,
) -> Api {
    denied(&app, &headers)?;
    valid_name(&input.id, "node id")?;
    if input.address.is_empty()
        || input.address.len() > 255
        || input
            .address
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(fail("invalid address"));
    }
    if input.key.is_empty() || input.key.len() > 1024 {
        return Err(fail("invalid key"));
    }
    if !input.entry && !input.exit {
        return Err(fail("node must be entry or exit"));
    }
    if let Some(country) = &input.country
        && !country.trim().is_empty()
        && country_code(country).is_none()
    {
        return Err(fail("country must be a two-letter code"));
    }
    let mut config = app.state.lock().await;
    if config.nodes.contains_key(&input.id) {
        return Err(fail("node exists"));
    }
    config.nodes.insert(
        input.id.clone(),
        Node {
            id: input.id.clone(),
            address: input.address,
            entry: input.entry,
            exit: input.exit,
            enabled: false,
            key: input.key,
            reality_pub: None,
            country: input.country.as_deref().and_then(country_code),
        },
    );
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"node": input.id}))
}

#[derive(Deserialize)]
struct Change {
    enabled: bool,
}

async fn set_node(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(change): Json<Change>,
) -> Api {
    denied(&app, &headers)?;
    let mut config = app.state.lock().await;
    let node = config
        .nodes
        .get_mut(&id)
        .ok_or((StatusCode::NOT_FOUND, "no node".to_string()))?;
    node.enabled = change.enabled;
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"node": id, "enabled": change.enabled}))
}

#[derive(Deserialize)]
struct CountryChange {
    country: Option<String>,
}

async fn set_node_country(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(change): Json<CountryChange>,
) -> Api {
    denied(&app, &headers)?;
    let country = match change.country.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(country_code(raw).ok_or_else(|| fail("country must be a two-letter code"))?)
        }
        _ => None,
    };
    let mut config = app.state.lock().await;
    let node = config
        .nodes
        .get_mut(&id)
        .ok_or((StatusCode::NOT_FOUND, "no node".to_string()))?;
    node.country = country.clone();
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"node": id, "country": country}))
}

#[derive(Deserialize)]
struct RoleChange {
    entry: bool,
    exit: bool,
}

/// Change a node's role (entry and/or exit). Routes are not rewritten automatically.
async fn set_node_role(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(change): Json<RoleChange>,
) -> Api {
    denied(&app, &headers)?;
    if !change.entry && !change.exit {
        return Err(fail("node must be entry or exit"));
    }
    let mut config = app.state.lock().await;
    let node = config
        .nodes
        .get_mut(&id)
        .ok_or((StatusCode::NOT_FOUND, "no node".to_string()))?;
    node.entry = change.entry;
    node.exit = change.exit;
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"node": id, "entry": change.entry, "exit": change.exit}))
}

#[derive(Deserialize)]
struct UserInput {
    name: String,
    route: Option<String>,
    #[serde(default)]
    squad: Option<String>,
}

async fn create_user(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<UserInput>,
) -> Api {
    denied(&app, &headers)?;
    valid_name(&input.name, "user name")?;
    if let Some(route) = &input.route {
        valid_name(route, "route")?;
    }
    let mut config = app.state.lock().await;
    if config.users.contains_key(&input.name) {
        return Err(fail("user exists"));
    }
    if let Some(route) = &input.route
        && !config.nodes.get(route).is_some_and(|n| n.enabled && n.exit)
    {
        return Err(fail("route must be an enabled exit"));
    }
    if let Some(squad) = &input.squad
        && !config.squads.contains_key(squad)
    {
        return Err(fail("squad does not exist"));
    }
    let uuid = fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .trim()
        .to_owned();
    if !valid_uuid(&uuid) {
        return Err(fail("uuid generation failed"));
    }
    config.users.insert(
        input.name.clone(),
        User {
            name: input.name.clone(),
            uuid,
            route: input.route,
            enabled: true,
            routes: BTreeMap::new(),
            squad: input.squad,
        },
    );
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": input.name}))
}

async fn set_user(
    State(app): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(change): Json<Change>,
) -> Api {
    denied(&app, &headers)?;
    let mut config = app.state.lock().await;
    let user = config
        .users
        .get_mut(&name)
        .ok_or((StatusCode::NOT_FOUND, "no user".to_string()))?;
    user.enabled = change.enabled;
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": name, "enabled": change.enabled}))
}

async fn delete_user(
    State(app): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Api {
    denied(&app, &headers)?;
    let mut config = app.state.lock().await;
    if config.users.remove(&name).is_none() {
        return Err((StatusCode::NOT_FOUND, "no user".to_string()));
    }
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": name, "deleted": true}))
}

/// A node authenticates with its bootstrap key. Entries receive the list of
/// enabled exits to forward failed direct connects to; exits receive users and
/// the entry settings needed to chain a user through an exit.
#[derive(Deserialize)]
struct RegisterInput {
    public_key: String,
}

async fn register_node(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<RegisterInput>,
) -> Api {
    let mut config = app.state.lock().await;
    {
        let node = config
            .nodes
            .get(&id)
            .ok_or((StatusCode::NOT_FOUND, "no node".to_string()))?;
        let expected = format!("Bearer {}", node.key);
        if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some(expected.as_str()) {
            return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
        }
    }
    let key = input.public_key;
    if !(42..=44).contains(&key.len())
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(fail("invalid public key"));
    }
    if let Some(node) = config.nodes.get_mut(&id) {
        node.reality_pub = Some(key);
    }
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"node": id}))
}

#[derive(Deserialize)]
struct RouteChange {
    route: Option<String>,
}

async fn set_user_route(
    State(app): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(change): Json<RouteChange>,
) -> Api {
    denied(&app, &headers)?;
    let mut config = app.state.lock().await;
    if let Some(route) = &change.route {
        valid_name(route, "route")?;
        if !config.nodes.get(route).is_some_and(|n| n.enabled && n.exit) {
            return Err(fail("route must be an enabled exit"));
        }
    }
    let user = config
        .users
        .get_mut(&name)
        .ok_or((StatusCode::NOT_FOUND, "no user".to_string()))?;
    user.route = change.route;
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": name}))
}

#[derive(Deserialize)]
struct RoutesChange {
    routes: BTreeMap<String, String>,
}

/// Per-entry exits: entry node id -> exit node id. An empty map falls back to `route`.
async fn set_user_routes(
    State(app): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(change): Json<RoutesChange>,
) -> Api {
    denied(&app, &headers)?;
    let mut config = app.state.lock().await;
    config.valid_routes(&change.routes)?;
    let user = config
        .users
        .get_mut(&name)
        .ok_or((StatusCode::NOT_FOUND, "no user".to_string()))?;
    user.routes = change.routes;
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": name}))
}

#[derive(Deserialize)]
struct SquadChange {
    squad: Option<String>,
}

async fn set_user_squad(
    State(app): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(change): Json<SquadChange>,
) -> Api {
    denied(&app, &headers)?;
    let mut config = app.state.lock().await;
    if let Some(squad) = &change.squad
        && !config.squads.contains_key(squad)
    {
        return Err(fail("squad does not exist"));
    }
    let user = config
        .users
        .get_mut(&name)
        .ok_or((StatusCode::NOT_FOUND, "no user".to_string()))?;
    user.squad = change.squad;
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": name}))
}

#[derive(Deserialize)]
struct SquadInput {
    name: String,
    #[serde(default)]
    routes: BTreeMap<String, String>,
}

/// Squad names are display labels: letters in any case, digits, `-` and `_`.
fn valid_squad_name(value: &str) -> std::result::Result<(), Failure> {
    if value.is_empty()
        || value.len() > 63
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(fail("invalid squad name"));
    }
    Ok(())
}

async fn create_squad(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<SquadInput>,
) -> Api {
    denied(&app, &headers)?;
    valid_squad_name(&input.name)?;
    let mut config = app.state.lock().await;
    if config.squads.contains_key(&input.name) {
        return Err(fail("squad exists"));
    }
    config.valid_routes(&input.routes)?;
    config.squads.insert(
        input.name.clone(),
        Squad {
            name: input.name.clone(),
            routes: input.routes,
        },
    );
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": input.name}))
}

async fn set_squad_routes(
    State(app): State<App>,
    headers: HeaderMap,
    Path(name): Path<String>,
    Json(change): Json<RoutesChange>,
) -> Api {
    denied(&app, &headers)?;
    let mut config = app.state.lock().await;
    config.valid_routes(&change.routes)?;
    let squad = config
        .squads
        .get_mut(&name)
        .ok_or((StatusCode::NOT_FOUND, "no squad".to_string()))?;
    squad.routes = change.routes;
    app.save(&config)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    json(serde_json::json!({"name": name}))
}

async fn node_config(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>) -> Api {
    let config = app.state.lock().await;
    let node = config
        .nodes
        .get(&id)
        .filter(|n| n.enabled)
        .ok_or((StatusCode::NOT_FOUND, "no node".to_string()))?;
    let expected = format!("Bearer {}", node.key);
    if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some(expected.as_str()) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let exits: Vec<_> = config
        .nodes
        .values()
        .filter(|n| n.exit && n.enabled && n.id != node.id)
        .map(|n| {
            serde_json::json!({
                "id": n.id,
                "address": n.address,
                "domain": format!("{}.15h1.ru", n.id),
                "public_key": n.reality_pub
            })
        })
        .collect();
    let users: Vec<_> = config
        .users
        .values()
        .filter(|u| u.enabled)
        .filter_map(|u| {
            let via = if node.entry {
                if !config.entry_has_user(u, &node.id) {
                    return None;
                }
                config.user_via(u, &node.id)
            } else if node.exit {
                if !config.exit_has_user(u, &node.id) {
                    return None;
                }
                Some(node.id.clone())
            } else {
                None
            };
            Some(serde_json::json!({"name": u.name, "uuid": u.uuid, "via": via}))
        })
        .collect();
    json(serde_json::json!({
        "id": node.id,
        "address": node.address,
        "domain": format!("{}.15h1.ru", node.id),
        "entry": node.entry,
        "exit": node.exit,
        "exits": exits,
        "users": users
    }))
}

async fn subscription(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> axum::response::Response {
    use axum::body::Body;
    use axum::http::Response;
    use axum::response::IntoResponse;
    use base64::Engine;
    let config = app.state.lock().await;
    let Some(user) = config.users.values().find(|u| u.enabled && u.uuid == id) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let mut raw: Vec<(&Node, String, String)> = Vec::new();
    for node in config.nodes.values().filter(|n| n.enabled && n.entry) {
        // A mapped subscription publishes only its entries; a route-based one keeps every entry.
        if config.effective_routes(user).is_some() && config.user_via(user, &node.id).is_none() {
            continue;
        }
        if let Some(pbk) = &node.reality_pub {
            let domain = format!("{}.15h1.ru", node.id);
            raw.push((node, domain, pbk.clone()));
        }
    }
    let entries: Vec<(&Node, String, String, String)> = {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        let mut out = Vec::new();
        for (node, domain, pbk) in raw {
            let exit = config.user_via(user, &node.id);
            let index = node.country.as_deref().map(|code| {
                let n = counts.entry(code).or_insert(0);
                *n += 1;
                *n
            });
            out.push((
                node,
                domain,
                pbk,
                chain_label(node, exit.as_deref(), index),
            ));
        }
        out
    };
    if entries.is_empty() {
        return (StatusCode::NOT_FOUND, "no entry nodes").into_response();
    }
    let ua = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let want_yaml = query
        .get("format")
        .is_some_and(|f| matches!(f.as_str(), "yaml" | "clash" | "mihomo"))
        || ua.contains("prizrak")
        || ua.contains("clash")
        || ua.contains("mihomo");
    let mut body = String::new();
    let content_type = if want_yaml {
        body.push_str(
            "mixed-port: 7890\nallow-lan: false\nmode: rule\nlog-level: info\nproxies:\n",
        );
        for (_, domain, pbk, label) in &entries {
            body.push_str(&format!(
                "  - name: \"{label}\"\n    type: vless\n    server: {domain}\n    port: 443\n    uuid: \"{}\"\n    udp: true\n    tls: true\n    servername: {domain}\n    client-fingerprint: chrome\n    alpn:\n      - h2\n    reality-opts:\n      public-key: \"{pbk}\"\n      short-id: \"{SHORT_ID}\"\n      support-x25519mlkem768: true\n    network: xhttp\n    xhttp-opts:\n      path: \"{XHTTP_PATH}\"\n      host: {domain}\n      mode: stream-one\n      reuse-settings:\n        max-concurrency: \"16-32\"\n        c-max-reuse-times: \"0\"\n        h-max-request-times: \"600-900\"\n        h-max-reusable-secs: \"1800-3000\"\n",
                user.uuid
            ));
        }
        body.push_str("proxy-groups:\n  - name: \"15h1VPN\"\n    type: select\n    proxies:\n");
        for (_, _, _, label) in &entries {
            body.push_str(&format!("      - \"{label}\"\n"));
        }
        body.push_str("rules:\n  - MATCH,15h1VPN\n");
        "text/yaml; charset=utf-8"
    } else {
        let mut links = Vec::new();
        for (_, domain, pbk, label) in &entries {
            links.push(format!(
                "vless://{}@{}:443?type=xhttp&encryption=none&security=reality&pbk={}&fp=chrome&sni={}&sid={}&spx=%2F&path={}&mode=auto&extra={}#{}",
                user.uuid,
                domain,
                pbk,
                domain,
                SHORT_ID,
                XHTTP_PATH.replace('/', "%2F"),
                pct("{\"xmux\":{\"maxConcurrency\":\"16-32\",\"cMaxReuseTimes\":\"0\",\"hMaxRequestTimes\":\"600-900\",\"hMaxReusableSecs\":\"1800-3000\"}}"),
                pct(label)
            ));
        }
        body = base64::engine::general_purpose::STANDARD.encode(links.join("\n"));
        "text/plain; charset=utf-8"
    };
    let web = format!("https://sub.15h1.ru/{}", user.uuid);
    Response::builder()
        .header("content-type", content_type)
        .header("cache-control", "no-store")
        .header("access-control-allow-origin", "*")
        .header("profile-title", "base64:MTVoMVZQTg==")
        .header("profile-update-interval", "12")
        .header("profile-web-page-url", web)
        .header("support-url", "https://t.me/lzvrpr")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn ui() -> axum::response::Response {
    use axum::{body::Body, http::Response, response::IntoResponse};
    Response::builder()
        .header("content-type", "text/html; charset=utf-8")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(include_str!("../ui/dist/index.html")))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn main() -> Result {
    let data = PathBuf::from(env::var("VPN_DATA")?);
    let admin = env::var("VPN_ADMIN_TOKEN")?;
    if admin.len() < 32 {
        return Err("VPN_ADMIN_TOKEN must be at least 32 characters".into());
    }
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&data)
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let config = App::load(&data);
    let app = App {
        data: Arc::new(data),
        admin: Arc::new(admin),
        state: Arc::new(Mutex::new(config)),
    };
    let routes = Router::new()
        .route("/healthz", get(health))
        .route("/api/overview", get(overview))
        .route("/api/node", post(create_node))
        .route("/api/node/{id}", post(set_node))
        .route("/api/node/{id}/country", post(set_node_country))
        .route("/api/node/{id}/role", post(set_node_role))
        .route("/api/node/{id}/config", get(node_config))
        .route("/api/node/{id}/register", post(register_node))
        .route("/api/user", post(create_user))
        .route("/api/user/{name}", post(set_user))
        .route("/api/user/{name}/route", post(set_user_route))
        .route("/api/user/{name}/routes", post(set_user_routes))
        .route("/api/user/{name}/squad", post(set_user_squad))
        .route("/api/user/{name}/delete", post(delete_user))
        .route("/api/squad", post(create_squad))
        .route("/api/squad/{name}/routes", post(set_squad_routes))
        .route("/sub/{uuid}", get(subscription))
        .fallback(get(ui))
        .with_state(app);
    let addr = env::var("VPN_BIND").unwrap_or_else(|_| "127.0.0.1:3000".into());
    tokio::runtime::Runtime::new()?.block_on(async {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        axum::serve(listener, routes)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
    })?;
    Ok(())
}

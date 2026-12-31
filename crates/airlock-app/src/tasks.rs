//! What the windows can ask for about tasks that are given in the app, and about the AI
//! providers that do them.
//!
//! Keys only ever go in this direction: a window can store one, but never read it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use airlock_agent::wire::{Endpoint, Kind, Trouble, address, home};
use airlock_agent::{Head, Order, State, Status, View, price};
use airlock_core::vault::providers::{Choice, Model, Provider, Spent, Wire};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State as Managed, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::App;
use crate::notice;

type Answered<T> = Result<T, String>;

/// Everything that is written for a window begins like a sentence.
fn say(e: String) -> String {
    match e.get(..1) {
        Some(c) => c.to_uppercase() + &e[1..],
        None => e,
    }
}

#[derive(Serialize)]
pub struct Work {
    /// In the order in which they were started.
    tasks: Vec<Status>,
    /// Providers that do not work at the moment, by id.
    troubles: BTreeMap<String, Trouble>,
}

#[tauri::command]
pub fn tasks(app: Managed<'_, App>) -> Work {
    Work {
        tasks: app.tasks.list(),
        troubles: app.tasks.troubles(),
    }
}

#[tauri::command]
pub async fn task_view(app: Managed<'_, App>, id: String, from: usize) -> Answered<View> {
    app.tasks.view(&id, from).await.map_err(say)
}

/// All conversations, latest first.
#[tauri::command]
pub async fn past_tasks(app: Managed<'_, App>) -> Answered<Vec<Head>> {
    app.tasks.heads().await.map_err(say)
}

/// A file that the user has picked for a task.
#[derive(Serialize)]
pub struct Attached {
    path: PathBuf,
    name: String,
    size: u64,
}

#[tauri::command]
pub async fn attach_files(window: WebviewWindow, app: Managed<'_, App>) -> Answered<Vec<Attached>> {
    let (tx, rx) = oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title(app.lang().pick("Files for the agent", "ملفات للوكيل"))
        .pick_files(move |files| drop(tx.send(files)));
    let files = rx.await.ok().flatten().unwrap_or_default();
    let paths: Vec<PathBuf> = files
        .into_iter()
        .filter_map(|f| f.into_path().ok())
        .collect();
    app.attached.lock().extend(paths.iter().cloned());
    let about = |p: PathBuf| Attached {
        name: p
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        size: std::fs::metadata(&p).map_or(0, |m| m.len()),
        path: p,
    };
    Ok(paths.into_iter().map(about).collect())
}

#[tauri::command]
pub async fn start_task(app: Managed<'_, App>, order: Order, when: String) -> Answered<String> {
    // Paths come from the file dialog only, now or for an earlier task.
    let new = |p: &PathBuf| !app.attached.lock().contains(p);
    if order.files.iter().any(new) {
        let before = app.tasks.heads().await.map_err(say)?;
        let known = |p: &Path| before.iter().any(|h| h.order.files.iter().any(|f| f == p));
        if order.files.iter().any(|p| new(p) && !known(p)) {
            return Err("Choose files with the dialog".into());
        }
    }
    app.tasks.start(order, &when).await.map_err(say)
}

#[tauri::command]
pub async fn tell_task(
    app: Managed<'_, App>,
    id: String,
    text: String,
    when: String,
) -> Answered<()> {
    app.tasks.tell(&id, &text, &when).await.map_err(say)
}

#[tauri::command]
pub fn pause_task(app: Managed<'_, App>, id: String, pause: bool) {
    app.tasks.pause(&id, pause);
}

/// Goes on after trouble, with another model if one is given.
#[tauri::command]
pub async fn go_on_task(app: Managed<'_, App>, id: String, model: Option<Choice>) -> Answered<()> {
    app.tasks.again(&id, model).await.map_err(say)
}

#[tauri::command]
pub async fn set_task_model(app: Managed<'_, App>, id: String, model: Choice) -> Answered<()> {
    app.tasks.set_model(&id, model).await.map_err(say)
}

#[tauri::command]
pub async fn end_task(app: Managed<'_, App>, id: String) -> Answered<()> {
    app.tasks.end(&id, "you ended it").await;
    Ok(())
}

/// Takes tasks that are over out of the list of running ones.
#[tauri::command]
pub fn put_away(app: Managed<'_, App>, id: Option<String>) {
    app.tasks.put_away(id.as_deref());
}

#[tauri::command]
pub async fn remove_task(app: Managed<'_, App>, id: String) -> Answered<()> {
    app.tasks.remove(&id).await.map_err(say)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownProvider {
    id: String,
    name: String,
    wire: Wire,
    url: String,
    /// The company that made the protocol, and not a server that is compatible with it.
    maker: bool,
    models: Vec<Model>,
    /// The last characters of its key.
    key_end: Option<String>,
    spent: Option<Spent>,
}

#[derive(Serialize)]
pub struct ShownProviders {
    list: Vec<ShownProvider>,
    model: Option<Choice>,
    fallback: Option<Choice>,
}

impl From<Provider> for ShownProvider {
    fn from(p: Provider) -> Self {
        Self {
            maker: home(p.wire) == Some(p.url.as_str()),
            id: p.id,
            name: p.name,
            wire: p.wire,
            url: p.url,
            models: p.models,
            key_end: p.key_end,
            spent: p.spent,
        }
    }
}

#[tauri::command]
pub async fn providers(app: Managed<'_, App>) -> Answered<ShownProviders> {
    let all = app.tasks.providers().await.map_err(say)?;
    Ok(ShownProviders {
        list: all.list.into_iter().map(Into::into).collect(),
        model: all.model,
        fallback: all.fallback,
    })
}

/// Where a provider is, as it was typed.
#[derive(Deserialize)]
pub struct Typed {
    /// Empty for a new one.
    id: String,
    wire: Wire,
    url: String,
    /// `None` for the one that is stored.
    key: Option<Zeroizing<String>>,
}

#[derive(Serialize)]
pub struct Offered {
    #[serde(flatten)]
    model: Model,
    /// Dollars for a million tokens that it reads and writes, if they are known.
    price: Option<(f64, f64)>,
}

/// Asks a provider for its models, which shows whether the address and the key are right.
#[tauri::command]
pub async fn test_provider(app: Managed<'_, App>, typed: Typed) -> Result<Vec<Offered>, Trouble> {
    let odd = |e: String| Trouble::new(Kind::Odd, say(e));
    let url = address(typed.wire, &typed.url).map_err(odd)?;
    let key = typed
        .key
        .map(|k| Zeroizing::new(k.trim().to_string()))
        .filter(|k| !k.is_empty());
    let mut e = Endpoint {
        wire: typed.wire,
        url,
        key,
    };
    let stored = app.tasks.providers().await.map_err(odd)?;
    let stored = stored.get(&typed.id).filter(|p| p.url == e.url);
    if let Some(p) = stored.filter(|_| e.key.is_none()) {
        e.key = app.tasks.endpoint(p).await.map_err(odd)?.key;
    }
    let models = app.tasks.test(&e).await?;
    if let Some(p) = stored {
        app.tasks.forget_trouble(&p.id);
    }
    let offered = |m: Model| Offered {
        price: price::per_million(e.wire, &e.url, &m.id),
        model: m,
    };
    Ok(models.into_iter().map(offered).collect())
}

#[tauri::command]
pub async fn save_provider(
    handle: AppHandle,
    app: Managed<'_, App>,
    typed: Typed,
    name: String,
    models: Vec<Model>,
) -> Answered<String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("Give it a name".into());
    }
    let p = Provider {
        id: typed.id,
        name,
        wire: typed.wire,
        url: address(typed.wire, &typed.url).map_err(say)?,
        models,
        key_end: None,
        created: 0,
        spent: None,
    };
    let vault = app.engine().vault().await.map_err(|e| say(e.message))?;
    let key = typed.key;
    let saved = tokio::task::spawn_blocking(move || {
        vault.set_provider(p, key.as_deref().map(|k| k.trim()))
    });
    let p = saved
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| say(e.to_string()))?;
    app.tasks.forget_trouble(&p.id);
    let _ = handle.emit("changed", ());
    Ok(p.id)
}

#[tauri::command]
pub async fn remove_provider(handle: AppHandle, app: Managed<'_, App>, id: String) -> Answered<()> {
    app.tasks.forget_trouble(&id);
    crate::commands::change(&app, move |v| v.remove_provider(&id)).await?;
    let _ = handle.emit("changed", ());
    Ok(())
}

/// The model of new tasks, and the one to offer when a provider fails.
#[tauri::command]
pub async fn choose_models(
    handle: AppHandle,
    app: Managed<'_, App>,
    model: Option<Choice>,
    fallback: Option<Choice>,
) -> Answered<()> {
    let set = move |v: &std::sync::Arc<airlock_core::vault::Vault>| {
        v.edit_providers(|all| {
            all.model = model;
            all.fallback = fallback;
        })
    };
    crate::commands::change(&app, set).await?;
    let _ = handle.emit("changed", ());
    Ok(())
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum Page {
    Keys,
    Billing,
}

/// Opens a page of a provider's website in the user's own browser. The window cannot say
/// which one: these are all there are.
#[tauri::command]
pub fn open_provider_page(wire: Wire, page: Page) -> Answered<()> {
    let url = match (wire, page) {
        (Wire::Anthropic, Page::Keys) => "https://platform.claude.com/keys/api-keys",
        (Wire::Anthropic, Page::Billing) => "https://platform.claude.com/spending/billing",
        (Wire::Responses, Page::Keys) => "https://platform.openai.com/api-keys",
        (Wire::Responses, Page::Billing) => {
            "https://platform.openai.com/settings/organization/billing/overview"
        }
        (Wire::Interactions, Page::Keys) => "https://aistudio.google.com/api-keys",
        (Wire::Interactions, Page::Billing) => "https://aistudio.google.com/billing",
        (Wire::Chat, _) => return Err("Airlock does not know the website of this provider".into()),
    };
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Tells the windows about changes, and the user about tasks that need nobody's eyes on
/// them any more.
pub async fn watch(app: AppHandle) {
    let state = app.state::<App>();
    let mut changed = state.tasks.changed();
    let mut before: BTreeMap<String, (State, Option<String>)> = BTreeMap::new();
    while changed.changed().await.is_ok() {
        let _ = app.emit("tasks", ());
        let list = state.tasks.list();
        let now: BTreeMap<_, _> = list
            .iter()
            .map(|t| {
                let what = (t.head.state.clone(), t.session.clone());
                (t.head.id.clone(), what)
            })
            .collect();
        let mut sessions = false;
        for t in &list {
            let old = before.get(&t.head.id);
            sessions |= old.map(|o| &o.1) != Some(&t.session);
            let was_working = matches!(old, Some((State::Working, _)));
            if was_working && !matches!(t.head.state, State::Working | State::Ended { .. }) {
                notice::show(&app, t);
            }
        }
        sessions |= before.len() != now.len();
        if sessions {
            let _ = app.emit("changed", ());
        }
        before = now;
        // A model writes many words in a second.
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
}

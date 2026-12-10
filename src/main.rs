mod auth;
mod chat;
mod config;
mod groups;
mod history;
mod model;
mod storage;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::Value;
use slint::{Model, ModelRc, SharedString, VecModel};
use tokio::sync::mpsc::{self, UnboundedSender};

use model::{msg, new_group, participant};

slint::include_modules!();

const DATA: &str = "data.json";
const MESSAGES: &str = "messages.db";
/// Mensajes en memoria entre todos los chats.
const MAX_IN_MEMORY: usize = 50;
/// Mensajes que se cargan de messages.db al entrar a un chat.
const LOAD: usize = 30;

/// Guarda un mensaje en messages.db y lo muestra: (grupo, nickname del autor, texto, fecha de envío del servidor).
type Push = Rc<dyn Fn(&Group, &str, &str, Option<&str>)>;

fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;

    let rt = Rc::new(tokio::runtime::Runtime::new().expect("no se pudo crear el runtime de tokio"));
    // Nickname del usuario logueado (el de /auth/me): lo setea sign_in; lo usa send.
    let nickname = Rc::new(RefCell::new(String::new()));
    // Tokens vigentes de la sesión: los setea sign_in y los renueva el chat; los usan las requests de grupos.
    let tokens: Rc<RefCell<Option<auth::Tokens>>> = Rc::default();
    // Canal hacia el WebSocket del chat de la sesión actual.
    let chat_tx: Rc<RefCell<Option<UnboundedSender<Value>>>> = Rc::default();
    // Tarea de tokio de ese WebSocket: al salir se espera a que cierre la conexión.
    let chat_task: Rc<RefCell<Option<tokio::task::JoinHandle<()>>>> = Rc::default();

    // Chats como pila: el más nuevo arriba (índice 0). Se cargan de data.json al iniciar sesión.
    let groups = Rc::new(VecModel::<Group>::default());
    ui.set_groups(ModelRc::from(groups.clone()));

    // Sin base de mensajes la app igual abre: los chats solo muestran lo que llega en la sesión.
    let db = Rc::new(history::open(MESSAGES).inspect_err(|e| eprintln!("Sin base de mensajes: {e}")).ok());
    // Ids de los chats abiertos, del más viejo al más reciente: define qué mensajes se descargan primero.
    let opened: Rc<RefCell<Vec<SharedString>>> = Rc::default();
    let push: Push = {
        let (g, d, o, n) = (groups.clone(), db.clone(), opened.clone(), nickname.clone());
        Rc::new(move |group, from, text, sent_at| {
            let saved = (*d).as_ref().map(|db| history::save(db, &group.id, from, text, sent_at));
            let time = saved.transpose().inspect_err(|e| eprintln!("No se pudo guardar el mensaje: {e}")).ok().flatten().unwrap_or_default();
            messages_of(group).push(msg(shown(from, &n.borrow()), text, &time));
            fit(&g, &o.borrow());
        })
    };

    // Deja `s` como la única sesión: guarda sus tokens en el keyring, borra los de las demás cuentas y abre el chat.
    let sign_in = {
        let (n, tk, g, r, tx, ct, w, p) = (nickname.clone(), tokens.clone(), groups.clone(), rt.clone(), chat_tx.clone(), chat_task.clone(), ui.as_weak(), push.clone());
        Rc::new(move |s: auth::Session| -> SharedString {
            let others = storage::load_accounts(DATA.as_ref()).unwrap_or_default();
            others.iter().filter(|n| **n != s.nickname).for_each(|n| auth::delete_token(n));
            let err = auth::save_tokens(&s.nickname, &s.tokens).and_then(|_| storage::add_account(DATA.as_ref(), &s.nickname)).err().unwrap_or_default();
            let saved = storage::load_groups(DATA.as_ref(), &s.nickname).inspect_err(|e| eprintln!("{e}")).unwrap_or_default();
            // El color sale de la posición desde el más viejo, para que no cambie entre aperturas.
            let mut all: Vec<_> = saved.iter().enumerate().map(|(i, (name, id))| sidebar_group(id, name, i)).collect();
            all.reverse();
            g.set_vec(all);
            *n.borrow_mut() = s.nickname.clone();
            *tk.borrow_mut() = Some(s.tokens.clone());
            sync_groups(&r, &g, &n, w.clone(), &s);
            // Reemplazar el canal suelta el anterior: eso cierra el WebSocket de la sesión previa.
            let (sender, task) = connect_chat(&r, &g, &tk, w.clone(), p.clone(), s);
            *tx.borrow_mut() = Some(sender);
            *ct.borrow_mut() = Some(task);
            err.into()
        })
    };

    // Panel de cuentas: si data.json tiene cuentas, se elige una antes del login.
    let accounts = storage::load_accounts(DATA.as_ref()).inspect_err(|e| eprintln!("{e}")).unwrap_or_default();
    ui.set_choosing_account(!accounts.is_empty());
    // Inicio automático: si una cuenta tiene tokens en el keyring y el servidor los acepta, se entra sin elegir cuenta.
    if let Some((nick, tokens)) = accounts.iter().find_map(|n| Some((n.clone(), auth::load_tokens(n)?))) {
        let si = sign_in.clone();
        run_busy(&ui, &rt, auth::restore(tokens), move |ui, r| match r {
            Ok(Some(s)) => {
                let e = si(s);
                if !e.is_empty() {
                    eprintln!("{e}");
                }
                ui.set_logged_in(true);
            }
            Ok(None) => ui.set_auth_error(session_expired(ui, &nick)),
            // Sin conexión no se sabe si venció: queda en el panel de cuentas para reintentar.
            Err(e) => eprintln!("No se pudo restaurar la sesión: {e}"),
        });
    }
    ui.set_accounts(ModelRc::new(VecModel::from(
        accounts.iter().map(|n| Account { nickname: n.as_str().into(), signed: auth::load_tokens(n).is_some() }).collect::<Vec<_>>(),
    )));

    // Muestra el resultado de un intento de entrada: "" entra, otro texto es el error.
    fn auth_result(ui: &AppWindow, e: SharedString) {
        ui.set_logged_in(e.is_empty());
        ui.set_auth_error(e);
    }

    let (r, si, w) = (rt.clone(), sign_in.clone(), ui.as_weak());
    ui.on_enter_account(move |nick| {
        let ui = w.unwrap();
        let Some(tokens) = auth::load_tokens(&nick) else { return auth_result(&ui, "Esa cuenta no tiene la sesión iniciada.".into()) };
        let si = si.clone();
        run_busy(&ui, &r, auth::restore(tokens), move |ui, res| {
            let e = match res {
                Ok(Some(s)) => si(s),
                Ok(None) => session_expired(ui, &nick),
                Err(e) => e.into(),
            };
            auth_result(ui, e);
        });
    });

    let (r, si, w) = (rt.clone(), sign_in.clone(), ui.as_weak());
    ui.on_login(move |email: SharedString, pass| {
        let ui = w.unwrap();
        let (email, pass) = (email.trim().to_owned(), pass.to_string());
        if email.is_empty() || pass.is_empty() {
            return auth_result(&ui, "Ingresá email y contraseña.".into());
        }
        let si = si.clone();
        run_busy(&ui, &r, async move { auth::login(&email, &pass).await }, move |ui, res| auth_result(ui, res.map_or_else(SharedString::from, |s| si(s))));
    });

    let (r, si, w) = (rt.clone(), sign_in.clone(), ui.as_weak());
    ui.on_register(move |name, nick, email, pass| {
        let ui = w.unwrap();
        let (name, nick, email, pass) = (name.trim().to_owned(), nick.trim().to_owned(), email.trim().to_owned(), pass.to_string());
        if nick.is_empty() || email.is_empty() || pass.is_empty() {
            return auth_result(&ui, "Nickname, email y contraseña son obligatorios.".into());
        }
        if nick.chars().count() > 32 {
            return auth_result(&ui, "El nickname admite hasta 32 caracteres.".into());
        }
        if !email.contains('@') {
            return auth_result(&ui, "Email inválido.".into());
        }
        let si = si.clone();
        let fut = async move { auth::register(&nick, Some(name.as_str()).filter(|n| !n.is_empty()), &email, &pass).await };
        run_busy(&ui, &r, fut, move |ui, res| {
            let e = match res {
                Ok(Some(s)) => si(s),
                Ok(None) => "Te mandamos un email para confirmar la cuenta; después iniciá sesión.".into(),
                Err(e) => e.into(),
            };
            auth_result(ui, e);
        });
    });

    // Se muestra recién cuando quedó en camino al servidor; el eco del propio mensaje se ignora al llegar.
    let (g, n, tx, p) = (groups.clone(), nickname.clone(), chat_tx.clone(), push.clone());
    ui.on_send(move |group, text| {
        let text = text.trim();
        let Some(group) = g.row_data(group as usize).filter(|_| !text.is_empty()) else { return };
        let sent = tx.borrow().as_ref().is_some_and(|tx| tx.send(chat::outgoing(&n.borrow(), &group.id, text)).is_ok());
        if !sent {
            return eprintln!("Sin conexión con el chat: el mensaje no se envió.");
        }
        let me = n.borrow().clone();
        p(&group, &me, text, None);
    });

    // Al entrar a un chat se cargan sus últimos mensajes y se descargan los que sobran de los demás.
    let (g, n) = (groups.clone(), nickname.clone());
    ui.on_open_chat(move |i| {
        let Some(group) = g.row_data(i as usize) else { return };
        {
            let mut o = opened.borrow_mut();
            o.retain(|id| *id != group.id);
            o.push(group.id.clone());
        }
        if let Some(db) = (*db).as_ref() {
            match history::last(db, &group.id, LOAD) {
                Ok(saved) => messages_of(&group).set_vec(saved.iter().map(|(from, text, time)| msg(shown(from, &n.borrow()), text, time)).collect::<Vec<_>>()),
                Err(e) => eprintln!("No se pudieron cargar los mensajes: {e}"),
            }
        }
        fit(&g, &opened.borrow());
    });

    let (g, r, n, tk, w) = (groups.clone(), rt.clone(), nickname.clone(), tokens.clone(), ui.as_weak());
    ui.on_create_group(move |name| {
        let ui = w.unwrap();
        let name = name.trim().to_owned();
        if name.is_empty() {
            return ui.set_group_error("Ingresá un nombre.".into());
        }
        let Some(t) = tk.borrow().clone() else { return ui.set_group_error("Iniciá sesión para crear un grupo.".into()) };
        let (g, n, fut_name) = (g.clone(), n.clone(), name.clone());
        run_busy(&ui, &r, async move { groups::create(&t, &fut_name).await }, move |ui, res| {
            match res.and_then(|id| storage::save_group(DATA.as_ref(), &n.borrow(), &name, &id).map(|_| id)) {
                Ok(id) => {
                    g.insert(0, sidebar_group(&id, &name, g.row_count()));
                    ui.invoke_group_created();
                }
                Err(e) => ui.set_group_error(e.into()),
            }
        });
    });

    // Los invitados ven el grupo cuando les llega el primer mensaje: el servidor no tiene un endpoint que liste sus grupos.
    let (g, tk, r, w) = (groups.clone(), tokens.clone(), rt.clone(), ui.as_weak());
    ui.on_invite(move |group, nick| {
        let ui = w.unwrap();
        let nick = nick.trim().to_owned();
        if nick.is_empty() {
            return ui.set_group_error("Ingresá un nickname.".into());
        }
        let (Some(group), Some(t)) = (g.row_data(group as usize), tk.borrow().clone()) else {
            return ui.set_group_error("Elegí un grupo e iniciá sesión para invitar.".into());
        };
        let id = group.id.to_string();
        run_busy(&ui, &r, async move { groups::invite(&t, &nick, &id).await }, |ui, res| match res {
            Ok(()) => ui.invoke_invited(),
            Err(e) => ui.set_group_error(e.into()),
        });
    });

    // Configuración del grupo abierta: sus miembros, la próxima página a pedir y si quien mira es admin.
    let members = Rc::new(VecModel::<Member>::default());
    ui.set_members(ModelRc::from(members.clone()));
    let next_page = Rc::new(Cell::new(0));
    let admin = Rc::new(Cell::new(false));

    // Pide la página `page` de miembros del grupo `i`: la 0 reemplaza la lista, las demás se agregan al final.
    let load_members = {
        let (g, r, n, tk, m, np, a, w) = (groups.clone(), rt.clone(), nickname.clone(), tokens.clone(), members.clone(), next_page.clone(), admin.clone(), ui.as_weak());
        Rc::new(move |i: i32, page: usize| {
            let ui = w.unwrap();
            let (Some(group), Some(t)) = (g.row_data(i as usize), tk.borrow().clone()) else { return ui.set_settings_error("Iniciá sesión para ver el grupo.".into()) };
            let id = group.id.to_string();
            let (n, m, np, a) = (n.clone(), m.clone(), np.clone(), a.clone());
            run_busy(&ui, &r, async move { groups::members(&t, &id, page).await }, move |ui, res| match res {
                Ok((list, more)) => {
                    let me = n.borrow();
                    // El propio integrante puede aparecer en cualquier página: recién ahí se sabe que es admin.
                    if !a.get() && list.iter().any(|(_, nick, admin)| *admin && *nick == *me) {
                        a.set(true);
                        for i in 0..m.row_count() {
                            let mut x = m.row_data(i).unwrap();
                            x.kickable = x.nickname != me.as_str() && !x.id.is_empty();
                            m.set_row_data(i, x);
                        }
                    }
                    let list = list.into_iter().map(|(id, nick, admin)| Member { kickable: a.get() && nick != *me && !id.is_empty(), id: id.into(), nickname: nick.into(), admin });
                    if page == 0 {
                        m.set_vec(list.collect::<Vec<_>>());
                    } else {
                        list.for_each(|x| m.push(x));
                    }
                    np.set(page + 1);
                    ui.set_more_members(more);
                }
                Err(e) => ui.set_settings_error(e.into()),
            });
        })
    };

    let (g, r, n, tk, m, a, lm, w) = (groups.clone(), rt.clone(), nickname.clone(), tokens.clone(), members.clone(), admin.clone(), load_members.clone(), ui.as_weak());
    ui.on_open_group_settings(move |i| {
        let ui = w.unwrap();
        ui.set_group_fields(ModelRc::default());
        ui.set_more_members(false);
        m.set_vec(vec![]);
        a.set(false);
        let (Some(group), Some(t)) = (g.row_data(i as usize), tk.borrow().clone()) else { return ui.set_settings_error("Iniciá sesión para ver el grupo.".into()) };
        let id = group.id.to_string();
        let (n, a, lm) = (n.clone(), a.clone(), lm.clone());
        run_busy(&ui, &r, async move { groups::data(&t, &id).await }, move |ui, res| match res {
            Ok(data) => {
                a.set(groups::is_admin(&data, &n.borrow()));
                let fields: Vec<_> = groups::fields(&data).into_iter().map(|(k, v)| Field { key: k.into(), value: v.into() }).collect();
                ui.set_group_fields(ModelRc::new(VecModel::from(fields)));
                // Los miembros se piden recién con el admin resuelto: de eso depende quién se puede expulsar.
                lm(i, 0);
            }
            Err(e) => ui.set_settings_error(e.into()),
        });
    });

    let (lm, np) = (load_members.clone(), next_page.clone());
    ui.on_load_members(move |i| lm(i, np.get()));

    let (g, r, tk, m, a, lm, w) = (groups.clone(), rt.clone(), tokens.clone(), members.clone(), admin.clone(), load_members.clone(), ui.as_weak());
    ui.on_kick(move |i, user_id| {
        let ui = w.unwrap();
        // kickable ya excluye a quien mira: no se puede expulsar a sí mismo.
        let allowed = a.get() && m.iter().any(|x| x.id == user_id && x.kickable);
        let (Some(group), Some(t)) = (g.row_data(i as usize).filter(|_| allowed), tk.borrow().clone()) else { return ui.set_settings_error("No podés expulsar a ese usuario.".into()) };
        let (id, user_id, lm) = (group.id.to_string(), user_id.to_string(), lm.clone());
        run_busy(&ui, &r, async move { groups::remove_user(&t, &id, &user_id).await }, move |ui, res| match res {
            Ok(()) => {
                ui.set_settings_error("".into());
                // Se vuelve a la primera página: con uno menos, las siguientes se corren un lugar.
                lm(i, 0);
            }
            Err(e) => ui.set_settings_error(e.into()),
        });
    });

    let (g, r, n, tk, w) = (groups.clone(), rt.clone(), nickname.clone(), tokens.clone(), ui.as_weak());
    ui.on_leave_group(move |i| {
        let ui = w.unwrap();
        let (Some(group), Some(t)) = (g.row_data(i as usize), tk.borrow().clone()) else { return ui.set_settings_error("Iniciá sesión para salir del grupo.".into()) };
        let id = group.id.to_string();
        let (g, n, fut_id) = (g.clone(), n.clone(), id.clone());
        run_busy(&ui, &r, async move { groups::exit(&t, &fut_id).await }, move |ui, res| match res {
            Ok(()) => {
                if let Err(e) = storage::remove_group(DATA.as_ref(), &n.borrow(), &id) {
                    eprintln!("{e}");
                }
                if let Some(pos) = g.iter().position(|x| x.id == id.as_str()) {
                    g.remove(pos);
                }
                ui.invoke_left_group();
            }
            Err(e) => ui.set_settings_error(e.into()),
        });
    });

    let res = ui.run();
    // Soltar el emisor hace que chat::run mande el Close al servidor; se espera a que lo haga antes de que el runtime se caiga con el proceso.
    chat_tx.borrow_mut().take();
    if let Some(task) = chat_task.borrow_mut().take() {
        let _ = rt.block_on(tokio::time::timeout(std::time::Duration::from_secs(2), task));
    }
    res
}

const COLORS: [u32; 5] = [0x3ba55d, 0xed4245, 0x9b59b6, 0xfaa61a, 0x1abc9c];

/// Grupo para la barra lateral; `i` es su posición desde el más viejo (define el color).
fn sidebar_group(id: &str, name: &str, i: usize) -> Group {
    new_group(id, name, None, COLORS[i % COLORS.len()], vec![], vec![participant("Yo", 0x5865f2, true)])
}

/// Autor tal como se muestra: "Yo" para el usuario logueado.
fn shown<'a>(from: &'a str, me: &str) -> &'a str {
    if from == me { "Yo" } else { from }
}

/// Descarga los mensajes más viejos hasta que entre todos los chats queden como mucho MAX_IN_MEMORY,
/// empezando por los chats nunca abiertos y siguiendo por los abiertos hace más tiempo (`opened`).
fn fit(groups: &VecModel<Group>, opened: &[SharedString]) {
    let mut gs: Vec<Group> = groups.iter().collect();
    // None (nunca abierto) queda antes que cualquier Some.
    gs.sort_by_key(|g| opened.iter().position(|id| *id == g.id));
    let lens: Vec<usize> = gs.iter().map(|g| messages_of(g).row_count()).collect();
    for (g, d) in gs.iter().zip(history::trim(&lens, MAX_IN_MEMORY)) {
        if d > 0 {
            let m = messages_of(g);
            m.set_vec(m.iter().skip(d).collect::<Vec<_>>());
        }
    }
}

fn messages_of(group: &Group) -> &VecModel<Message> {
    group.messages.as_any().downcast_ref::<VecModel<Message>>().unwrap()
}

/// El grupo `id` de la barra lateral; si no está, lo agrega arriba.
fn show_group(g: &VecModel<Group>, w: &slint::Weak<AppWindow>, id: &str, name: &str) -> Group {
    if let Some(x) = g.iter().find(|x| x.id == id) {
        return x;
    }
    let x = sidebar_group(id, name, g.row_count());
    g.insert(0, x.clone());
    // El chat abierto bajó un lugar: se corrige para que siga seleccionado.
    if let Some(ui) = w.upgrade().filter(|ui| ui.get_selected() >= 0) {
        ui.set_selected(ui.get_selected() + 1);
    }
    x
}

/// Pide al servidor los grupos de `s` y agrega arriba (y a data.json) los que no estén guardados por id.
fn sync_groups(rt: &tokio::runtime::Runtime, groups: &Rc<VecModel<Group>>, current: &Rc<RefCell<String>>, w: slint::Weak<AppWindow>, s: &auth::Session) {
    let (t, nick) = (s.tokens.clone(), s.nickname.clone());
    let task = rt.spawn(async move { groups::of_user(&t, &nick).await });
    let (g, cur, nick) = (groups.clone(), current.clone(), s.nickname.clone());
    let spawned = slint::spawn_local(async move {
        let added = match task.await {
            Ok(Ok(remote)) => storage::merge_groups(DATA.as_ref(), &nick, &remote),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(e.to_string()),
        };
        let added = match added {
            Ok(a) => a,
            Err(e) => return eprintln!("No se pudieron sincronizar los grupos: {e}"),
        };
        // Se cambió de cuenta mientras tanto: la barra lateral ya es de otra.
        if *cur.borrow() != nick {
            return;
        }
        for (name, id) in &added {
            show_group(&g, &w, id, name);
        }
    });
    if let Err(e) = spawned {
        eprintln!("No se pudieron sincronizar los grupos: {e}");
    }
}

/// Abre el WebSocket del chat de `s` en tokio y muestra en `groups` lo que llega. Devuelve el canal para enviar y la tarea del WebSocket.
fn connect_chat(
    rt: &tokio::runtime::Runtime,
    groups: &Rc<VecModel<Group>>,
    tokens: &Rc<RefCell<Option<auth::Tokens>>>,
    w: slint::Weak<AppWindow>,
    push: Push,
    s: auth::Session,
) -> (UnboundedSender<Value>, tokio::task::JoinHandle<()>) {
    let (out_tx, out_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let url = config::ws_url();
    let task = rt.spawn(async move {
        let reason = match url {
            Ok(url) => chat::run(url.to_string(), s.tokens, out_rx, ev_tx).await,
            Err(e) => e,
        };
        eprintln!("Chat terminado: {reason}");
    });
    let (g, tk, nick) = (groups.clone(), tokens.clone(), s.nickname);
    let spawned = slint::spawn_local(async move {
        while let Some(ev) = ev_rx.recv().await {
            match ev {
                // Los propios ya se guardaron y mostraron al enviarlos.
                chat::Event::Message { user, .. } if user == nick => {}
                chat::Event::Message { user, group_id, group_name, text, sent_at } => {
                    // Grupo al que se unió fuera de la app: se guarda (merge: no duplica si ya estaba).
                    if !g.iter().any(|x| x.id == group_id.as_str()) {
                        if let Err(e) = storage::merge_groups(DATA.as_ref(), &nick, &[(group_name.clone(), group_id.clone())]) {
                            eprintln!("{e}");
                        }
                    }
                    push(&show_group(&g, &w, &group_id, &group_name), &user, &text, sent_at.as_deref());
                }
                chat::Event::AddedToGroup { id, name } => {
                    if let Err(e) = storage::merge_groups(DATA.as_ref(), &nick, &[(name.clone(), id.clone())]) {
                        eprintln!("{e}");
                    }
                    show_group(&g, &w, &id, &name);
                }
                chat::Event::Tokens(t) => {
                    if let Err(e) = auth::save_tokens(&nick, &t) {
                        eprintln!("{e}");
                    }
                    *tk.borrow_mut() = Some(t);
                }
                chat::Event::Error(e) => eprintln!("Error del chat: {e}"),
                chat::Event::Refresh => {}
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("No se pudo escuchar el chat: {e}");
    }
    (out_tx, task)
}

/// Corre `fut` en tokio sin bloquear la UI, mostrando la animación de carga (`busy`) hasta que termina;
/// `done` recibe el resultado en el hilo de la UI. Si ya hay otra operación en curso, no hace nada.
fn run_busy<T: Send + 'static>(ui: &AppWindow, rt: &tokio::runtime::Runtime, fut: impl Future<Output = T> + Send + 'static, done: impl FnOnce(&AppWindow, T) + 'static) {
    if ui.get_busy() {
        return;
    }
    ui.set_busy(true);
    let (task, w) = (rt.spawn(fut), ui.as_weak());
    let spawned = slint::spawn_local(async move {
        let res = task.await;
        let Some(ui) = w.upgrade() else { return };
        ui.set_busy(false);
        match res {
            Ok(v) => done(&ui, v),
            Err(e) => eprintln!("La operación falló: {e}"),
        }
    });
    if let Err(e) = spawned {
        eprintln!("No se pudo lanzar la operación: {e}");
        ui.set_busy(false);
    }
}

/// Sesión vencida: borra los tokens del keyring y manda al login. Devuelve el mensaje a mostrar.
fn session_expired(ui: &AppWindow, nickname: &str) -> SharedString {
    auth::delete_token(nickname);
    ui.set_choosing_account(false);
    "Tu sesión venció. Iniciá sesión de nuevo.".into()
}

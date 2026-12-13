//! Wordbound Phase 0 spike (native .smod, side = "both").
//!
//! Throwaway plumbing proof, no speech recognition and no language
//! packs yet. Three proofs, each reported in chat with a [Wordbound]
//! tag so the phone test result is unmistakable:
//!
//! - `/wordbound mic` lists input devices, opens the microphone at
//!   16 kHz mono through `host.open_microphone`, drains PCM on a
//!   thread for four seconds, and reports frames read, peak and RMS
//!   level, dropped frames, and a SILENCE or SIGNAL verdict. This is
//!   the test that decides whether Starling's permission scanner gap
//!   (it does not recognise `open_microphone`) leaves an API-only mod
//!   capturing silence on Android. No dead capture calls are planted
//!   to trip the scanner; the honest result is the point.
//! - `/wordbound delete` asks the server half, over a typed payload, to
//!   delete every copy of the held item type through
//!   `player.set_inventory_slot`. Integrated worlds only; on a
//!   remote server it refuses in chat and says why.
//! - New-item detection: `client_tick_pre` diffs the local player's
//!   inventory menu snapshot against the previous tick and names
//!   each new item type in chat. The first snapshot after joining is
//!   the baseline, so carried items never spam.
//!
//! Audio is measured on the device and never sent anywhere.

use mod_api::text::TextStyle;
use mod_api::{
    self, ClientHost, ClientPlayerLoggingInEvent, ClientPlayerLoggingOutEvent, ClientTickPreEvent,
    Command, CommandInvocation, Hooks, IPayloadContext, ItemKey, MicSpec, PayloadId,
    RegisterClientCommandsEvent, Registrar, RegistrationContext, Text, ToClient, ToServer,
};
use std::collections::BTreeSet;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

mod engine;

/// The player's own inventory menu, as the client shows it: 46 slots
/// (crafting result, grid and armour, then the main inventory, the
/// hotbar, and the off hand). Same read Durability Ping proves on
/// device; menu slot map 5 to 8 armour, 9 to 35 main, 36 to 44
/// hotbar, 45 off hand.
const INVENTORY_MENU_SLOTS: usize = 46;

/// How long `/wordbound mic` listens.
const MIC_SECONDS: u64 = 4;

/// The typed payload channel between the two halves. The body is one
/// string in the engine's tab-separated codec.
const CHANNEL: &str = "wordbound:spike";

/// Payload tokens from registration: client to server requests and
/// server to client reports on the one channel.
static TOKENS: LazyLock<Mutex<Option<(ToServer<String>, ToClient<String>)>>> =
    LazyLock::new(|| Mutex::new(None));

/// Item types seen on the previous tick. None until the first
/// snapshot in a world, which becomes the join baseline.
static KNOWN: LazyLock<Mutex<Option<BTreeSet<String>>>> = LazyLock::new(|| Mutex::new(None));

/// A finished microphone report waiting for the next tick to print,
/// since the drain thread has no host to chat through.
static MIC_REPORT: LazyLock<Mutex<Option<Vec<String>>>> = LazyLock::new(|| Mutex::new(None));

/// True while a microphone drain is running, so a second `/wordbound
/// mic` refuses instead of opening the device twice.
static MIC_RUNNING: LazyLock<Mutex<bool>> = LazyLock::new(|| Mutex::new(false));

#[derive(Default)]
struct Mod;

/// One tagged chat line. The tag colour matches the other mods'
/// amber; the body stays plain for readability in screenshots.
fn say(host: &mut dyn ClientHost, line: &str) {
    let mut tag_style = TextStyle::default();
    tag_style.color = Some("#dc8d2c".to_string());
    tag_style.bold = Some(true);
    let text = Text::literal("[Wordbound] ")
        .with_style(tag_style)
        .append(Text::literal(line));
    let _ = host.chat_line(text);
}

fn say_lines(host: &mut dyn ClientHost, lines: &[String]) {
    for line in lines {
        say(host, line);
    }
}

/// An item's id (`minecraft:diamond_pickaxe`).
fn item_id(host: &dyn ClientHost, key: ItemKey) -> Option<String> {
    key.id(host).map(str::to_string)
}

/// Every item type in the local player's inventory menu right now,
/// or None when no player is in a world or another menu (a chest, a
/// furnace) is open, since that menu's slots are not the player's.
fn inventory_types(host: &dyn ClientHost) -> Option<BTreeSet<String>> {
    let player = host.local_player()?;
    let menu = player.container_menu(host)?;
    if menu.slot_count(host) != Some(INVENTORY_MENU_SLOTS) {
        return None;
    }
    let mut types = BTreeSet::new();
    // Armour, main inventory, hotbar, off hand. The crafting result
    // and grid (0 to 4) are not inventory and stay out.
    for slot in 5..INVENTORY_MENU_SLOTS {
        if let Some(Some(stack)) = menu.slot(host, slot) {
            if let Some(id) = item_id(host, stack.item()) {
                types.insert(id);
            }
        }
    }
    Some(types)
}

/// The held item's id, from the selected hotbar slot.
fn held_item(host: &dyn ClientHost) -> Option<String> {
    let player = host.local_player()?;
    let selected = player.selected_slot(host)?;
    let menu = player.container_menu(host)?;
    if menu.slot_count(host) != Some(INVENTORY_MENU_SLOTS) {
        return None;
    }
    let stack = menu.slot(host, 36 + selected)??;
    item_id(host, stack.item())
}

/// Whether this window owns the connected integrated server, plus
/// the world folder name when it does.
fn integrated(host: &dyn ClientHost) -> Option<(bool, Option<String>)> {
    let server = host.client_session().client_server()?;
    Some((
        server.integrated_local,
        server.save_folder.map(str::to_string),
    ))
}

/// `/wordbound mic`: list devices, open 16 kHz mono, drain on a thread.
fn command_mic(host: &mut dyn ClientHost) {
    {
        let mut running = MIC_RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if *running {
            say(
                host,
                "Microphone test already running, wait for its report.",
            );
            return;
        }
        *running = true;
    }
    let mut lines = Vec::new();
    match host.microphone_devices() {
        Ok(devices) => {
            if devices.is_empty() {
                lines.push("Devices: none listed.".to_string());
            } else {
                for device in &devices {
                    lines.push(format!("Device: {}", device.label));
                }
            }
        }
        Err(refusal) => lines.push(format!("Device list refused: {refusal} ({refusal:?}).")),
    }
    say_lines(host, &lines);
    match host.open_microphone(&MicSpec::new(1, 16_000)) {
        Ok(mic) => {
            say(
                host,
                &format!(
                    "Microphone open at {} Hz, {} channel(s). Listening for {MIC_SECONDS} seconds, speak now.",
                    mic.rate(),
                    mic.channels()
                ),
            );
            std::thread::spawn(move || {
                let started = Instant::now();
                let mut stats = engine::MicStats::default();
                let mut frames: u64 = 0;
                let mut buffer = vec![0i16; 1600];
                while started.elapsed() < Duration::from_secs(MIC_SECONDS) {
                    let read = mic.read(&mut buffer) as usize;
                    if read > 0 {
                        frames += read as u64;
                        stats.push(&buffer[..read]);
                    } else {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                let dropped = mic.dropped_frames();
                let was_open = mic.is_open();
                mic.close();
                let verdict = match stats.verdict() {
                    engine::MicVerdict::Signal => "VERDICT: SIGNAL. Real audio was captured.",
                    engine::MicVerdict::Silence => {
                        "VERDICT: SILENCE. Frames arrived with no signal, the shape of a microphone the OS never granted."
                    }
                    engine::MicVerdict::NoSamples => {
                        "VERDICT: NO SAMPLES. The stream opened but no frames arrived."
                    }
                };
                let report = vec![
                    format!(
                        "Microphone report: {frames} frames in {MIC_SECONDS} s at 16000 Hz mono, dropped {dropped}, stream open at end: {was_open}."
                    ),
                    format!(
                        "Peak {}, RMS {:.1}, nonzero samples {} of {} (full scale 32768).",
                        stats.peak,
                        stats.rms(),
                        stats.nonzero,
                        stats.samples
                    ),
                    verdict.to_string(),
                ];
                let mut slot = MIC_REPORT.lock().unwrap_or_else(|e| e.into_inner());
                *slot = Some(report);
                let mut running = MIC_RUNNING.lock().unwrap_or_else(|e| e.into_inner());
                *running = false;
            });
        }
        Err(refusal) => {
            say(
                host,
                &format!("Microphone open refused: {refusal} ({refusal:?})."),
            );
            let mut running = MIC_RUNNING.lock().unwrap_or_else(|e| e.into_inner());
            *running = false;
        }
    }
}

/// `/wordbound delete`: ask the server half to delete the held type.
fn command_delete(host: &mut dyn ClientHost) {
    match integrated(host) {
        Some((true, _)) => {}
        Some((false, _)) => {
            say(
                host,
                "Delete refused: this is a remote server, and a client mod cannot delete items there. Join a singleplayer world to test deletion.",
            );
            return;
        }
        None => {
            say(host, "Delete refused: no world is connected.");
            return;
        }
    }
    let Some(item) = held_item(host) else {
        say(
            host,
            "Delete refused: hold an item first, the held slot is empty or unreadable.",
        );
        return;
    };
    let tokens = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((to_server, _)) = tokens.as_ref() else {
        say(host, "Delete refused: payload channel was not registered.");
        return;
    };
    let request = String::from_utf8(engine::encode_delete_request(&item))
        .expect("the engine codec writes UTF-8");
    match to_server.send(host, &request) {
        Ok(_) => say(
            host,
            &format!("Asked the server half to delete every copy of {item}."),
        ),
        Err(error) => say(host, &format!("Delete request send refused: {error:?}.")),
    }
}

/// `/wordbound status`: where we are and what detection knows.
fn command_status(host: &mut dyn ClientHost) {
    match integrated(host) {
        Some((true, folder)) => say(
            host,
            &format!(
                "Integrated singleplayer world (folder {}). Deletion is available.",
                folder.as_deref().unwrap_or("unknown")
            ),
        ),
        Some((false, _)) => say(
            host,
            "Remote server. Detection and microphone work; deletion refuses by design.",
        ),
        None => say(host, "No world connected."),
    }
    let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    match known.as_ref() {
        Some(types) => say(
            host,
            &format!("Detection baseline holds {} item type(s).", types.len()),
        ),
        None => say(host, "Detection baseline not seeded yet."),
    }
}

fn execute_command(host: &mut dyn ClientHost, invocation: &CommandInvocation) -> Option<i32> {
    if !host.on(engine::ID) {
        return None;
    }
    match invocation.literals.get(1).map(String::as_str) {
        Some("mic") => command_mic(host),
        Some("delete") => command_delete(host),
        Some("status") => command_status(host),
        _ => {
            say(
                host,
                "Spike commands: /wordbound mic, /wordbound delete, /wordbound status.",
            );
        }
    }
    Some(0)
}

/// Server half of the channel: decode the request, delete every
/// copy of the item type from the sender's inventory, report back
/// on the same connection. Refusals are reported, never silent.
fn on_delete_request(body: String, context: &mut dyn IPayloadContext) -> Result<(), String> {
    let reply = |context: &mut dyn IPayloadContext, bytes: Vec<u8>| {
        let text = String::from_utf8(bytes).expect("the engine codec writes UTF-8");
        let tokens = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, to_client)) = tokens.as_ref() {
            let _ = to_client.reply(context, &text);
        }
    };
    let Some(item_id) = engine::decode_delete_request(body.as_bytes()) else {
        reply(
            context,
            engine::encode_refusal("bad-request", "The delete request could not be read."),
        );
        return Ok(());
    };
    let player = match context.player() {
        Ok(player) => player,
        Err(error) => {
            reply(
                context,
                engine::encode_refusal(
                    "no-player",
                    &format!("No player behind the request: {error:?}."),
                ),
            );
            return Ok(());
        }
    };
    let host = match context.server_host() {
        Ok(host) => host,
        Err(error) => {
            reply(
                context,
                engine::encode_refusal(
                    "wrong-side",
                    &format!("Server host unavailable: {error:?}."),
                ),
            );
            return Ok(());
        }
    };
    // Snapshot every slot holding the type before writing anything.
    let listing = player.with_inventory(&*host, |view| {
        view.iter()
            .filter_map(|(slot, stack)| {
                stack
                    .item()
                    .id(&*host)
                    .map(|id| (slot, id.to_string(), stack.count()))
            })
            .collect::<Vec<_>>()
    });
    let Some(listing) = listing else {
        reply(
            context,
            engine::encode_refusal("stale", "The player's inventory could not be read."),
        );
        return Ok(());
    };
    let (plan, items) = engine::delete_plan(&listing, &item_id);
    let mut cleared = 0u32;
    for slot in &plan {
        match player.set_inventory_slot(host, *slot, None) {
            Ok(()) => cleared += 1,
            Err(refusal) => {
                reply(
                    context,
                    engine::encode_refusal(
                        "write-refused",
                        &format!("Slot {slot} refused the delete write: {refusal:?}."),
                    ),
                );
                return Ok(());
            }
        }
    }
    reply(
        context,
        engine::encode_delete_report(&item_id, cleared, items),
    );
    Ok(())
}

/// Client half of the channel: print the server half's report.
fn on_delete_report(body: String, context: &mut dyn IPayloadContext) -> Result<(), String> {
    let Ok(host) = context.client_host() else {
        return Ok(());
    };
    match engine::decode_delete_report(body.as_bytes()) {
        Some(engine::DeleteReport::Deleted {
            item_id,
            slots_cleared,
            items_removed,
        }) => say(
            host,
            &format!(
                "Server half deleted {items_removed} item(s) of {item_id} from {slots_cleared} slot(s)."
            ),
        ),
        Some(engine::DeleteReport::Refused { tag, message }) => {
            say(host, &format!("Server half refused ({tag}): {message}"))
        }
        None => say(host, "Server half sent a report that could not be read."),
    }
    Ok(())
}

#[mod_api::sunrise_mod]
impl Hooks for Mod {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        // One typed channel, both directions. Registration runs on
        // each half; the tokens are the same claim either way.
        let tokens = r
            .payload_handlers()
            .registrar("1")
            .play_bidirectional_typed::<String>(
                PayloadId(CHANNEL.into()),
                on_delete_request,
                on_delete_report,
            );
        let mut slot = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(tokens);
    }

    fn register_client_commands(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut RegisterClientCommandsEvent<'_>,
    ) {
        for usage in [
            "wordbound",
            "wordbound mic",
            "wordbound delete",
            "wordbound status",
        ] {
            event
                .commands
                .push(Command::new(usage).executes_client(execute_command));
        }
    }

    fn client_tick_pre(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPreEvent) {
        if !host.on(engine::ID) {
            return;
        }
        // Print a finished microphone report from the drain thread.
        let report = {
            let mut slot = MIC_REPORT.lock().unwrap_or_else(|e| e.into_inner());
            slot.take()
        };
        if let Some(lines) = report {
            say_lines(host, &lines);
        }
        // New-item detection by snapshot diffing. A snapshot that
        // cannot be read (another menu open, no player) keeps the
        // previous baseline instead of resetting it.
        let Some(current) = inventory_types(host) else {
            return;
        };
        let fresh = {
            let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
            let fresh = engine::new_item_types(known.as_ref(), &current);
            *known = Some(current);
            fresh
        };
        for item in fresh {
            say(host, &format!("New item type: {item}"));
        }
    }

    fn client_player_logging_in(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut ClientPlayerLoggingInEvent,
    ) {
        // The next snapshot is the join baseline.
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        *known = None;
    }

    fn client_player_logging_out(
        &self,
        _host: &mut dyn ClientHost,
        _event: &mut ClientPlayerLoggingOutEvent,
    ) {
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        *known = None;
    }
}

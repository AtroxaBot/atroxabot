# To do: the Linux tray icon

Status: **nothing built.** This says what has to be made, in what order, and when it is done.

Today, on Linux, closing the window minimises it (`CloseAction::Background` is only offered on Windows
and macOS: `BACKGROUND` in `crates/desktop/src/tray.rs`), and a notification is `notify-send`, which
cannot say that it was clicked. With a tray icon Linux gets what Windows has: the window goes away, an
icon brings it back, and a click on a notification opens the session it was about.

## Why it is not a small job

Linux has no call for "put an icon in the tray". Desktops agreed on **StatusNotifierItem** (KDE's
specification, also used by GNOME's AppIndicator extension, Cinnamon, XFCE, Budgie, waybar and others),
and it is spoken over **D-Bus**: the app is a small D-Bus *service* that the desktop's tray asks for
its icon, title and menu. The old way (XEmbed, `_NET_SYSTEM_TRAY`) is X11 only and gone from Wayland:
do not build it.

So the job is a D-Bus client, written by hand (see the rules), and three interfaces on top of it.

## What exists and stays as it is

- `tray.rs`: `Tray::start(on_event)`, `show`, `hide`, `notify`, and `TrayEvent::{Open, Quit, Notice,
  NoticeGone}`. The Windows tray is the model: the Linux one gets the same calls and sends the same
  events, so `app.rs` needs no Linux branch beyond what is listed under step 5.
- `app.rs`: `go_to_background` already hides the window when a tray exists and minimises when
  `Tray::start` failed; `restore`, `end_notice`, `deliver` and `notice_for` already handle a tray that
  shows notifications. **Never strand a hidden window**: the window is only hidden while an icon that
  brings it back is really shown (see "No tray to ask" below).
- `platform::notify` (`notify-send`) stays as the fallback when the session bus cannot be reached.

## Steps

### 1. A D-Bus client (`crates/desktop/src/dbus.rs`, Linux only)

Blocking I/O on a thread of its own, as everywhere in the app; no async runtime.

- **Connect** to the session bus: the address is in `DBUS_SESSION_BUS_ADDRESS`
  (`unix:path=…` or `unix:abstract=…`; several, separated by `;`, are tried in turn); without the
  variable, `$XDG_RUNTIME_DIR/bus`. Only `unix:` transports; anything else is "no bus".
- **Authenticate**: send a zero byte, then `AUTH EXTERNAL <the user id's digits in hex>`, expect
  `OK <guid>`, send `BEGIN`. No `NEGOTIATE_UNIX_FD`.
- **Marshal and unmarshal messages**: little-endian header (type, flags, version 1, body length,
  serial, header fields as `a(yv)` padded to 8), and bodies of the types the three interfaces need:
  `y b n q i u x t d s o g`, arrays, structs, dict entries and variants. Alignment rules are the
  specification's (each type aligns to its size; structs and dict entries to 8; arrays to their
  element).
- **Limits, since this reads what another program sends**: a message of at most 1 MiB (the bus allows
  128 MiB; nothing here needs it), arrays at most what is left of the message, nesting at most 32
  deep (the specification says 64), strings must be UTF-8 and end in a zero byte. A message that
  breaks a rule ends the connection: the tray is then gone and the window is brought back (below).
- **The calls needed**: `Hello`, `RequestName`, `AddMatch`, sending a method call and waiting for its
  reply by serial (with a timeout of a few seconds), answering a method call (return or error),
  sending a signal.
- **Tests** (run on every platform: the marshaller has no `cfg`): round trips of every type, the
  alignment of each, the worked example message from the D-Bus specification byte for byte, and
  hostile input (a length past the end, an array larger than the message, nesting past the limit, a
  signature that does not match the body, text that is not UTF-8, a cut-off header): each is an error,
  none panics, none allocates what the length field claims.

### 2. The item (`org.kde.StatusNotifierItem`)

- Own the name `org.kde.StatusNotifierItem-<pid>-1` and serve the object `/StatusNotifierItem`.
- Answer `org.freedesktop.DBus.Properties` `Get` and `GetAll` with: `Category` = `ApplicationStatus`,
  `Id` = `atroxabot`, `Title` = `AtroxaBot`, `Status` = `Active` (`Passive` when hidden by `hide`),
  `IconName` = `atroxabot` (the icon `packaging/linux/install.sh` installs), `IconPixmap` = the app's
  icon as ARGB32 in network byte order at 22, 24, 32 and 48 pixels (for when the icon theme lacks
  it; made once from `crates/desktop/assets/icon/256.png`, which the app already carries for its window), `Menu` = `/MenuBar`,
  `ItemIsMenu` = false, `ToolTip` = (`""`, no pixmaps, `AtroxaBot`, `""`).
- Answer `Activate(x, y)` (the click) with `TrayEvent::Open`; `SecondaryActivate` the same;
  `ContextMenu(x, y)` and `Scroll` with nothing (the desktop shows the menu from step 3).
- Answer `org.freedesktop.DBus.Introspectable.Introspect` with the XML of exactly what is served:
  some trays read it before they show an item.
- Call `org.kde.StatusNotifierWatcher.RegisterStatusNotifierItem(<our name>)` on
  `/StatusNotifierWatcher`.
- `show` and `hide` change `Status` and send the `NewStatus` signal: the name is kept for as long as
  the app runs, so nothing races a second `RequestName`.

### 3. The menu (`com.canonical.dbusmenu` on `/MenuBar`)

Two rows, as on Windows: **Open AtroxaBot** and **Quit**.

- `GetLayout(parent, depth, properties)` returns revision 1 and the root with its two children
  (`label`, `enabled` = true, `visible` = true); `GetGroupProperties`, `GetProperty`,
  `AboutToShow` (returns false: nothing changed) and `AboutToShowGroup` are answered, since trays
  differ in which they call first.
- `Event(id, "clicked", …)` and `EventGroup` send `TrayEvent::Open` or `TrayEvent::Quit`.
- Properties `Version` = 3, `Status` = `normal`, `TextDirection` = `ltr`, `IconThemePath` = empty.

### 4. Notifications a click can answer (`org.freedesktop.Notifications`)

Replaces `notify-send` whenever the bus is there, since the connection is.

- `Notify(app_name "AtroxaBot", replaces_id 0, app_icon "atroxabot", summary, body, actions
  ["default", "Open"], hints {desktop-entry: "atroxabot", suppress-sound or sound-name as today},
  expire_timeout -1)` returns the notification's id. The body is markup where the server says so
  (`GetCapabilities` has `body-markup`): keep `platform::markup`.
- Match the signals `ActionInvoked(id, "default")` → `TrayEvent::Notice` and `NotificationClosed(id,
  reason)` → `TrayEvent::NoticeGone`, only for ids this app was given.
- `Tray::notify` on Linux then has the Windows one's shape, and `App::deliver` loses its
  `cfg(not(windows))` branch for Linux (macOS keeps `osascript`).

### 5. What changes outside the new files

- `tray.rs`: `BACKGROUND` becomes true on Linux; `CloseAction::detail` says "the tray icon brings it
  back" there too; the `cfg(not(windows))` stub stays for macOS only.
- `app.rs`: nothing but the `deliver` branch of step 4. `go_to_background` already falls back to
  minimising when there is no tray.
- A second start of the app should wake the running one, as `wake_running` does on Windows: own the
  well-known name `com.atroxabot.App` with `DBUS_NAME_FLAG_DO_NOT_QUEUE`; a start that finds it taken
  calls its `Open` method and exits.

## No tray to ask

GNOME shows no tray without the AppIndicator extension, and a minimal window manager may have none.

- `RegisterStatusNotifierItem` fails, or `org.kde.StatusNotifierWatcher` has no owner: there is no
  tray. `Tray::start` still succeeds (notifications work over the same connection), but the tray
  reports that it cannot show an icon, and closing **minimises** as today.
- Watch `NameOwnerChanged` for `org.kde.StatusNotifierWatcher`: a tray that appears later is
  registered with; one that goes away (the panel crashed, the extension was switched off) while the
  window is hidden sends `TrayEvent::Open`, so the window comes back.
- The connection to the bus ends: the same, `TrayEvent::Open`.
- The settings' "When the window is closed" says on such a desktop that there is no tray to keep the
  icon in, rather than offering what would only minimise.

## Rules that bind this

- **No new dependency** (`zbus` needs an async runtime, `dbus` links libdbus, `ksni` and
  `tray-icon` pull in both or GTK): the wire format is small and specified, and is written by hand
  with tests, as the Windows tray is written against Win32.
- No `unwrap` on what the bus sends; every public item documented; `clippy::pedantic` clean.
- Nothing is polled: the thread blocks on the socket, and an idle app still draws nothing.
- Only the session bus is spoken to, and only the three services named here plus the bus itself.

## How to test

Unit tests cover the marshaller (step 1) and the answers to `GetAll`, `GetLayout` and `Introspect`
(built as bytes and read back). The rest needs a Linux desktop, which the build machine is not:

1. KDE Plasma (Wayland and X11): the icon shows, a click opens, the menu's two rows work, the icon
   leaves when the window is back and no notice waits.
2. GNOME with the AppIndicator extension: the same; and with the extension off: closing minimises,
   and the settings say why.
3. `dbus-monitor --session` shows no message of ours while the app idles.
4. Kill the panel (`kquitapp6 plasmashell`) while the window is hidden: the window comes back.
5. A notification's click opens its session; one that times out leaves no icon behind.
6. `busctl --user introspect org.kde.StatusNotifierItem-<pid>-1 /StatusNotifierItem` lists what
   step 2 says, and `d-feet` or `busctl call` can press each menu row.

## Done means

All six checks above were run on KDE and on GNOME, the README's "Known limits" no longer says Linux
has no tray, and its notes on closing the window and on notifications say what Linux now does.

## Where the formats are written down

- D-Bus specification: <https://dbus.freedesktop.org/doc/dbus-specification.html>
- StatusNotifierItem: <https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/>
- DBusMenu: <https://github.com/AyatanaIndicators/libdbusmenu/blob/master/libdbusmenu-glib/dbus-menu.xml>
- Desktop notifications: <https://specifications.freedesktop.org/notification-spec/latest/>

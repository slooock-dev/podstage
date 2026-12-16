"""German (de) translation catalog. Keys are the English source strings.

A new source string gets an entry, also when the German text is identical:
tests/test_i18n.py fails on a string without one. Older identical terms
(Session, Setup, Start, Stop, Port, Login, Pause …) are listed there in
``MISSING_DE`` instead; the English fallback yields correct German for them.
Referenced page/button names use »…« guillemets, matching the code style.
"""


TEXTS: dict[str, str] = {
    # -- app shell / global state ----------------------------------------
    "○ stopped": "○ gestoppt",
    "● running": "● läuft",
    "Sandboxes": "Sandboxen",
    "Quit podstage?": "podstage beenden?",
    "Sandbox '{name}' is streaming. Quitting stops it.\n\nStop and quit?":
        "Sandbox '{name}' streamt. Beenden stoppt sie.\n\nStoppen und "
        "beenden?",
    "A session is streaming. Quitting stops it.\n\nStop and quit?":
        "Eine Session streamt. Beenden stoppt sie.\n\nStoppen und beenden?",
    "Session is starting or stopping. Quit afterwards.":
        "Session startet oder stoppt. Danach beenden.",

    # -- logs page -------------------------------------------------------
    "Clear": "Leeren",
    "Resume": "Weiter",

    # -- session page ----------------------------------------------------
    "Pair …": "Pairen …",
    "Pair a Moonlight client by PIN": "Moonlight-Client per PIN koppeln",
    "Game": "Spiel",
    "Preview": "Vorschau",
    "Refresh every": "Aktualisieren alle",
    "Capture interval, 0 = off.": "Aufnahme-Intervall, 0 = aus.",
    "{w}x{h}@{r} | follows the connected client":
        "{w}x{h}@{r} | folgt dem verbundenen Client",
    "Preview is off": "Vorschau ist aus",
    "waiting for preview …": "warte auf Vorschau …",
    "no new frames": "keine neuen Frames",
    "Stream quality": "Stream-Qualität",
    "NVENC preset": "NVENC-Preset",
    "Apply live": "Live übernehmen",
    "Apply immediately to the running session (stream briefly reconnects)":
        "Auf die laufende Session sofort anwenden (Stream verbindet kurz neu)",
    "Bitrate and codec: set in Moonlight.":
        "Bitrate und Codec: in Moonlight einstellen.",
    "Error correction": "Fehlerkorrektur",
    "Keep without client": "Ohne Client halten",
    " min": " min",
    "Time without a client before moonshine ends the session and game.":
        "Zeit ohne Client, bevor moonshine Session und Spiel beendet.",
    "moonshine default ({pct} %)": "moonshine-Standard ({pct} %)",
    "Packet-loss redundancy; more costs bandwidth. 0 = off.":
        "Redundanz gegen Paketverlust; mehr kostet Bandbreite. 0 = aus.",
    "Saved. Applies at the next session start.":
        "Gespeichert. Gilt ab dem nächsten Session-Start.",
    "{backend} has no live settings.": "{backend} hat keine Live-Einstellungen.",
    "Larger: fewer artifacts in fast motion. 0 = default.":
        "Größer: weniger Artefakte bei schneller Bewegung. 0 = Standard.",
    "Open sunshine web UI": "sunshine Web-UI öffnen",
    "Saved. 'Apply live' applies it now.":
        "Gespeichert. »Live übernehmen« wendet es jetzt an.",
    "starting …": "startet …",
    "stopping …": "stoppt …",
    "Error": "Fehler",
    "Big Picture / menu": "Big Picture / Menü",
    "{n} session(s)": "{n} Session(s)",
    "Starting container (provisioning + podman) …":
        "Container wird gestartet (Provisionierung + podman) …",
    "'{name}' picks its resolution at startup.\nResolution for this session:":
        "'{name}' wählt seine Auflösung beim Start.\nAuflösung für diese "
        "Session:",
    "PIN submitted but no pairing completed. Restart the "
    "pairing in Moonlight.":
        "PIN übermittelt, aber kein Pairing abgeschlossen. Pairing in "
        "Moonlight neu starten.",
    "Client '{name}' paired. Moonlight can stream now.":
        "Client '{name}' gepairt. Moonlight kann jetzt streamen.",
    "Pairing failed: {msg}": "Pairing fehlgeschlagen: {msg}",
    "Applying live … (stream briefly interrupts)":
        "Wende live an … (Stream unterbricht kurz)",
    "Applied live. The stream is reconnecting.":
        "Live angewendet. Der Stream verbindet sich neu.",
    "Saved. No session running.": "Gespeichert. Keine Session läuft.",
    "Saved. Live apply failed: {msg}":
        "Gespeichert. Live-Anwendung fehlgeschlagen: {msg}",
    "Not saved: {msg}": "Nicht gespeichert: {msg}",
    "Not saved: at most {n} characters, no control characters.":
        "Nicht gespeichert: höchstens {n} Zeichen, keine Steuerzeichen.",
    "Server name": "Servername",
    "Name in Moonlight. Empty: the default shown.":
        "Name in Moonlight. Leer: der angezeigte Standard.",
    "auto (client decides)": "automatisch (Client entscheidet)",
    "generic HID": "generisches HID",
    "'auto' follows the client; pin one if a client gets the wrong pad.":
        "'auto' folgt dem Client; eines festlegen, wenn ein Client das "
        "falsche Pad bekommt.",

    # -- pair dialog -----------------------------------------------------
    "Pair client": "Client pairen",
    "PIN from Moonlight, e.g. 1234": "PIN aus Moonlight, z. B. 1234",
    "Device name": "Gerätename",
    "Select '{server}' in Moonlight and enter the 4-digit PIN it shows here.":
        "In Moonlight »{server}« auswählen und die angezeigte 4-stellige "
        "PIN hier eintragen.",

    # -- sunshine web UI dialog ------------------------------------------
    "sunshine web UI": "sunshine Web-UI",
    "User": "Benutzer",
    "Password": "Passwort",
    "Copy password": "Passwort kopieren",
    "Open in browser": "Im Browser öffnen",
    "Close": "Schließen",

    # -- NVENC quality presets ------------------------------------------
    "fastest encoding (default)": "schnellste Kodierung (Standard)",
    "faster": "schneller",
    "fast": "schnell",
    "balanced": "ausgewogen",
    "slow": "langsam",
    "slower": "langsamer",
    "best quality": "beste Qualität",
    "off": "aus",
    "quarter resolution (default)": "Viertel-Auflösung (Standard)",
    "full resolution": "volle Auflösung",

    # -- VAAPI quality (AMD/Intel) --------------------------------------
    "VAAPI quality": "VAAPI-Qualität",
    "Rate control": "Ratensteuerung",
    "Strict RC buffer": "Strikter RC-Puffer",
    "auto (default)": "auto (Standard)",
    "speed": "Geschwindigkeit",
    "quality": "Qualität",
    "variable bitrate": "variable Bitrate",
    "constant bitrate": "konstante Bitrate",
    "constant quality (QP)": "konstante Qualität (QP)",
    "intelligent constant quality": "intelligente konstante Qualität",
    "quality-defined VBR": "qualitätsdefiniertes VBR",
    "average VBR": "durchschnittliches VBR",
    "VAAPI quality profile: the encoder's speed/quality tradeoff.":
        "VAAPI-Qualitätsprofil: Abwägung zwischen Geschwindigkeit und Qualität "
        "des Encoders.",
    "VAAPI rate-control mode. Not every mode works on every GPU.":
        "VAAPI-Ratensteuerung. Nicht jeder Modus läuft auf jeder GPU.",
    "Fewer dropped frames on scene changes, at the cost of quality "
    "during motion.":
        "Weniger verworfene Frames bei Szenenwechseln, dafür Qualitätsverlust "
        "bei Bewegung.",

    # -- sandbox page: table + buttons ----------------------------------
    "Steam sandboxes": "Steam-Sandboxen",
    "Resolution": "Auflösung",
    "Size": "Größe",
    "New …": "Neu …",
    "Edit …": "Bearbeiten …",
    "Delete …": "Löschen …",
    "Start Steam login": "Steam-Login starten",
    "Clear overlay …": "Overlay leeren …",
    "Discards this sandbox's writes to the shared libraries.":
        "Verwirft die Schreibzugriffe dieser Sandbox auf die geteilten "
        "Bibliotheken.",
    "Clear overlay?": "Overlay leeren?",
    "Discard '{name}'s overlay ({size})? Session game updates are lost and "
    "re-apply. Host libraries and HOME stay.":
        "'{name}'-Overlay ({size}) verwerfen? Spiel-Updates aus Sessions "
        "gehen verloren und werden neu angewendet. Host-Bibliotheken und "
        "HOME bleiben.",
    "Overlay of '{name}' cleared.": "Overlay von '{name}' geleert.",
    "Pick at startup": "Beim Start wählen",
    "✓ logged in": "✓ angemeldet",
    "empty": "leer",
    "✗ no login": "✗ kein Login",
    "Streamed login": "Gestreamter Login",
    "Extra mounts": "Zusätzliche Mounts",
    "One folder per line, read-only overlay; ':rw' to write.":
        "Ein Ordner pro Zeile, schreibgeschütztes Overlay; ':rw' zum "
        "Schreiben.",
    "Steam sign-in in Big Picture, over the stream.":
        "Steam-Anmeldung in Big Picture über den Stream.",
    "Sign in to Steam over the stream: connect with Moonlight and use the QR code (Steam Mobile "
    "App) or the on-screen keyboard.":
        "Über den Stream bei Steam anmelden: mit Moonlight verbinden, dann per QR-Code "
        "(Steam-Mobile-App) oder Bildschirmtastatur.",
    "Starting login session …": "Starte Login-Session …",
    "Login session failed: {msg}": "Login-Session fehlgeschlagen: {msg}",
    "Login session running: sign in via Moonlight (QR or keyboard).":
        "Login-Session läuft: per Moonlight anmelden (QR oder Tastatur).",

    # -- sandbox page: profile dialog -----------------------------------
    "Edit profile": "Profil bearbeiten",
    "New profile": "Neues Profil",
    "custom": "benutzerdefiniert",
    "e.g. deck, laptop, livingroom": "z. B. deck, laptop, wohnzimmer",
    "WidthxHeight@Hz, e.g. 1920x1080@60": "BreitexHöhe@Hz, z. B. 1920x1080@60",
    "Moonlight port": "Moonlight-Port",
    "A removed sandbox used this port. If pairing fails, delete its old host in Moonlight.":
        "Eine entfernte Sandbox hat diesen Port genutzt. Schlägt das Pairing fehl, ihren "
        "alten Host in Moonlight löschen.",
    "Backend": "Backend",
    "Backend: {name}": "Backend: {name}",
    "moonshine needs Vulkan Video encode (RTX, RDNA2+, Arc).":
        "moonshine braucht Vulkan-Video-Encode (RTX, RDNA2+, Arc).",
    "Needs Vulkan Video encode (RTX, RDNA2+, Arc) and its image (Setup).":
        "Braucht Vulkan-Video-Encode (RTX, RDNA2+, Arc) und sein Image "
        "(Setup).",
    "Keyboard": "Tastatur",
    "variant, e.g. nodeadkeys": "Variante, z. B. nodeadkeys",
    "XKB layout. Empty: us.": "XKB-Layout. Leer: us.",
    "Games in this sandbox": "Spiele in dieser Sandbox",
    "Include every installed game (and any you add later)":
        "Alle installierten Spiele einschließen (auch später hinzugefügte)",
    "Filter games …": "Spiele filtern …",
    "No installed games found. Log in to the "
    "sandbox's Steam first.":
        "Keine installierten Spiele gefunden. Logge dich zuerst in das Steam "
        "der Sandbox ein.",
    "All {total} games included.": "Alle {total} Spiele einbezogen.",
    "{n} of {total} games selected.": "{n} von {total} Spielen ausgewählt.",

    # -- sandbox page: delete dialog ------------------------------------
    "Delete '{name}'": "'{name}' löschen",
    "Remove only the profile (keep sandbox data)":
        "Nur das Profil entfernen (Sandbox-Daten behalten)",
    "Delete profile AND sandbox data: {home} ({size})":
        "Profil UND Sandbox-Daten löschen: {home} ({size})",
    "Type '{name}' to confirm": "Zum Bestätigen '{name}' eintippen",
    "Deletes the Steam login, settings and saves.":
        "Löscht den Steam-Login, die Einstellungen und Spielstände.",

    # -- sandbox page: status messages ----------------------------------
    "Profile '{name}' created. Log in next.":
        "Profil '{name}' angelegt. Als Nächstes anmelden.",
    "No profile selected.": "Kein Profil ausgewählt.",
    "Profile '{name}' saved.": "Profil '{name}' gespeichert.",
    "Stop the running session first.": "Die laufende Session erst stoppen.",
    "Deleting {home} …": "Lösche {home} …",
    "Deleted profile and sandbox data of '{name}'.":
        "Profil und Sandbox-Daten von '{name}' gelöscht.",
    "Profile '{name}' removed (sandbox data kept at {home}).":
        "Profil '{name}' entfernt (Sandbox-Daten bleiben unter {home}).",
    "Error: {msg}": "Fehler: {msg}",
    "A Steam login is already running.": "Es läuft bereits ein Steam-Login.",
    "Steam login": "Steam-Login",
    "Start the sandbox Steam on the desktop? Desktop Steam closes "
    "first.\n\nLog in, confirm Steam Guard, quit Steam.":
        "Sandbox-Steam auf dem Desktop starten? Desktop-Steam wird zuerst "
        "geschlossen.\n\nAnmelden, Steam Guard bestätigen, Steam beenden.",
    "Start the sandbox Steam on the desktop?\n\nLog in, confirm Steam "
    "Guard, quit Steam.":
        "Sandbox-Steam auf dem Desktop starten?\n\nAnmelden, Steam Guard "
        "bestätigen, Steam beenden.",
    "Closing desktop Steam …": "Schließe Desktop-Steam …",
    "Preparing sandbox …": "Bereite Sandbox vor …",
    "Preparation failed: {msg}": "Vorbereitung fehlgeschlagen: {msg}",
    "Steam is running isolated for '{name}'. Log in, then close Steam (Steam → Exit).":
        "Steam läuft isoliert für '{name}'. Anmelden und danach Steam schließen (Steam → Beenden).",
    "Steam could not be started. Is it installed?":
        "Steam konnte nicht gestartet werden. Ist es installiert?",
    "Profile vanished. Nothing was provisioned.":
        "Profil verschwunden. Nichts provisioniert.",
    "Steam exited without a login. Try again.":
        "Steam wurde ohne Anmeldung beendet. Erneut versuchen.",
    "Login detected, provisioning the game library …":
        "Login erkannt, provisioniere Spiele-Bibliothek …",
    "'{name}' is set up.": "'{name}' ist eingerichtet.",
    "Provisioning failed: {msg}": "Provisionierung fehlgeschlagen: {msg}",

    # -- setup page ------------------------------------------------------
    "Preflight checks": "Preflight-Checks",
    # "Host" and "Streaming" are identical in German, so the English fallback
    # already covers those two check-group headings.
    "{name} backend": "Backend {name}",
    "Re-check": "Neu prüfen",
    "checking …": "prüfe …",
    "Check failed: {msg}": "Prüfung fehlgeschlagen: {msg}",
    "{fails} blocker(s), {warns} warning(s). Fix top to bottom.":
        "{fails} Blocker, {warns} Warnung(en). Von oben nach unten beheben.",
    "Ready, {warns} warning(s).": "Bereit, {warns} Warnung(en).",
    "All set ✓": "Alles eingerichtet ✓",
    "Sandbox location": "Sandbox-Speicherort",
    "Moves the existing sandboxes.": "Verschiebt die vorhandenen Sandboxes.",
    "Change …": "Ändern …",
    "Choose a folder for the sandbox homes":
        "Ordner für die Sandbox-Homes wählen",
    "Stop the running session before moving sandboxes.":
        "Stoppe die laufende Session, bevor du Sandboxes verschiebst.",
    "Sandbox location unchanged.": "Sandbox-Speicherort unverändert.",
    "Sandboxes moved to {path}.": "Sandboxes nach {path} verschoben.",
    "Desktop integration": "Desktop-Integration",
    "At login": "Beim Login",
    "Start at login": "Beim Login starten",
    "Do nothing": "Nichts tun",
    "Start podstage in the tray": "podstage im Tray starten",
    "Open the podstage window": "podstage-Fenster öffnen",
    "No tray on this desktop.": "Kein Tray auf diesem Desktop.",
    "No tray on this desktop. On GNOME, install the AppIndicator extension.":
        "Kein Tray auf diesem Desktop. Unter GNOME die AppIndicator-Erweiterung "
        "installieren.",
    "Load in the tray": "Last im Tray",
    "Always": "Immer",
    "While the window is open": "Solange das Fenster offen ist",
    "Off": "Aus",
    "At login: {e}": "Beim Login: {e}",
    "Start podstage at login, minimized to the tray?":
        "podstage beim Login minimiert im Tray starten?",
    "Show in the distribution's application menu":
        "Im Anwendungsmenü der Distribution anzeigen",
    "Keep the AppImage in ~/Applications": "AppImage in ~/Applications ablegen",
    "Also move the AppImage to ~/Applications":
        "AppImage auch nach ~/Applications verschieben",
    "Move the AppImage": "AppImage verschieben",
    "Not moved: {e}": "Nicht verschoben: {e}",
    "An action is still running.": "Eine Aktion läuft noch.",
    "Moved to {path}. An action is still running: restart podstage once it "
    "has finished.":
        "Nach {path} verschoben. Eine Aktion läuft noch: podstage danach neu "
        "starten.",
    "Moved to {path}, but it did not start. Start podstage from there.":
        "Nach {path} verschoben, ließ sich aber nicht starten. podstage von "
        "dort starten.",
    "Streaming": "Streaming",
    "Close the desktop Steam when a session starts":
        "Desktop-Steam beim Start einer Session schließen",
    "Off: turn off \"Guide Button Focuses Steam\" in desktop Steam.":
        "Aus: »Guide-Taste fokussiert Steam« im Desktop-Steam "
        "ausschalten.",
    "Language": "Sprache",
    "Automatic (system)": "Automatisch (System)",
    "This Python lacks {pkgs}, so podstage cannot save its settings. "
    "Install it for this interpreter:\n\n{cmd}":
        "Diesem Python fehlt {pkgs}, damit kann podstage keine Einstellungen "
        "speichern. Für diesen Interpreter installieren:\n\n{cmd}",
    "Language saved. Restart the GUI to apply.":
        "Sprache gespeichert. GUI neu starten, um sie zu übernehmen.",
    "pkexec missing: run fixes with sudo (podstage setup).":
        "pkexec fehlt: Fixes mit sudo ausführen (podstage setup).",
    "Build image": "Image bauen",
    "Install (pkexec)": "Installieren (pkexec)",
    "Fix (pkexec)": "Beheben (pkexec)",
    "Fix": "Beheben",
    "Fix all": "Alle beheben",
    "Fix all (pkexec)": "Alle beheben (pkexec)",
    "Fixed {n}.": "{n} behoben.",
    "Failed: {names}.": "Fehlgeschlagen: {names}.",
    "Added to the application menu.": "Im Anwendungsmenü hinzugefügt.",
    "Removed from the application menu.": "Aus dem Anwendungsmenü entfernt.",
    "Application menu: {e}": "Anwendungsmenü: {e}",
    "{label} running …": "{label} läuft …",
    "Image built.": "Image gebaut.",
    "Building {image} | step {n}/{total} | {what}":
        "Baue {image} | Schritt {n}/{total} | {what}",
    "Clean up": "Aufräumen",
    "No superseded images.": "Keine überholten Images.",
    "Removed {n} superseded image(s), {gb} GB.":
        "{n} überholte(s) Image(s) entfernt, {gb} GB.",
    "Keep the last preview frame during static scenes":
        "Bei statischem Bild das letzte Vorschaubild behalten",
    "Off: hidden 45 s after the last frame.":
        "Aus: 45 s nach dem letzten Frame ausgeblendet.",
    "Experimental features": "Experimentelle Features",
    "Needs a current runtime image.": "Braucht ein aktuelles Runtime-Image.",
    "HDR stream": "HDR-Stream",
    "DualSense pad (gyro, sunshine)": "DualSense-Pad (Gyro, sunshine)",
    "DualSense instead of the Xbox pad (gyro, glyphs). Needs "
    "/dev/uhid. Deck: Steam Input off in Moonlight.":
        "DualSense statt des Xbox-Pads (Gyro, Tastensymbole). Braucht "
        "/dev/uhid. Deck: Steam Input in Moonlight ausschalten.",
    "Compositor HDR; stream HDR unverified.":
        "Compositor-HDR; HDR im Stream ungeprüft.",
    "Performance metrics (FPS)": "Performance-Metriken (FPS)",
    "Needs gamescope 3.16+.": "Braucht gamescope 3.16+.",
    "Hold Select to press Guide": "Select halten drückt Guide",
    "For clients that cannot send Guide, such as a Steam Deck.":
        "Für Clients, die Guide nicht senden können, etwa ein Steam "
        "Deck.",
    "Applies at the next session start.":
        "Gilt ab dem nächsten Session-Start.",
    "Reconnect gamepad": "Gamepad neu verbinden",
    "Write game updates to the host library":
        "Spiel-Updates in die Host-Library schreiben",
    "Shared libraries read/write: sandbox updates reach the host.":
        "Geteilte Bibliotheken lesen/schreiben: Sandbox-Updates erreichen "
        "den Host.",
    "Host library": "Host-Library",
    "Briefly disconnects and reconnects the streamed pads.":
        "Trennt die gestreamten Pads kurz und verbindet sie neu.",
    "Gamepads disconnected and reconnected.":
        "Gamepads getrennt und neu verbunden.",
    "reconnecting …": "verbinde neu …",
    "Gamepad reconnect (sunshine)": "Gamepad-Reconnect (sunshine)",
    "Fakes an unplug/replug. Not for DualSense or moonshine pads.":
        "Täuscht Ab- und Anstecken vor. Nicht für DualSense- oder "
        "moonshine-Pads.",
    "Mouse && keyboard input (sunshine)":
        "Maus- && Tastatur-Eingabe (sunshine)",
    "Off for controller-only clients.": "Aus für reine Controller-Clients.",
    "Experimental features apply from the next session start.":
        "Experimentelle Features gelten ab dem nächsten Session-Start.",
    "Installed: {current}": "Installiert: {current}",
    "Check for updates": "Auf Updates prüfen",
    "Open release page": "Release-Seite öffnen",
    "podstage {current} is up to date.": "podstage {current} ist aktuell.",
    "Version {latest} is available (installed: {current}).":
        "Version {latest} ist verfügbar (installiert: {current}).",
    "The release notes mention an image rebuild.":
        "Die Release-Notes erwähnen einen Image-Rebuild.",
    "Update check failed: {msg}": "Update-Prüfung fehlgeschlagen: {msg}",
    "udev rules installed.": "udev-Regeln installiert.",
    "Done.": "Erledigt.",

    # -- setup page: uninstall --------------------------------------------
    "Remove podstage": "podstage entfernen",
    "Also delete sandboxes (Steam logins, saves)":
        "Auch Sandboxen löschen (Steam-Logins, Spielstände)",
    "Also remove shared pieces": "Auch geteilte Teile entfernen",
    "Uninstall …": "Deinstallieren …",
    "Nothing to remove.": "Nichts zu entfernen.",
    "Remove podstage?": "podstage entfernen?",
    "This removes:": "Das entfernt:",
    "(shared, kept)": "(geteilt, bleibt)",
    "pkexec is missing. Finish with the CLI: "
    "podstage uninstall":
        "pkexec fehlt. Mit der CLI abschließen: podstage uninstall",
    "Removed ({done}). Still present: {names}":
        "Entfernt ({done}). Noch vorhanden: {names}",
    "podstage removed, no residues found. ({done})":
        "podstage entfernt, keine Rückstände gefunden. ({done})",

    # -- start gates (ui.codes.BLOCKER_TEXT) -------------------------------
    "Not set up: needs a Steam login.":
        "Nicht eingerichtet: braucht einen Steam-Login.",
    "No Steam login yet.": "Noch kein Steam-Login.",
    "The sandbox Steam is open on the desktop; starting closes it.":
        "Das Sandbox-Steam ist auf dem Desktop offen; der Start schließt "
        "es.",
    "This sandbox picks its resolution at startup. Choose one.":
        "Diese Sandbox wählt ihre Auflösung beim Start. Bitte eine wählen.",
    "A game of this sandbox runs on the desktop. Quit it or start anyway.":
        "Ein Spiel dieser Sandbox läuft auf dem Desktop. Beenden oder "
        "trotzdem starten.",
    "Desktop Steam closes for the session.":
        "Desktop-Steam wird für die Session geschlossen.",
    "A session is already running. Stop it first.":
        "Es läuft bereits eine Session. Zuerst stoppen.",
    "udev rules outdated: client input can reach the desktop. Fix on "
    "Setup.":
        "udev-Regeln veraltet: Client-Eingaben können den Desktop "
        "erreichen. Fix unter Setup.",
    "The streaming image is not built. Build it on Setup.":
        "Das Streaming-Image ist nicht gebaut. Unter Setup bauen.",
    "Another start or stop is running. Try again shortly.":
        "Ein anderer Start oder Stopp läuft. Gleich nochmal versuchen.",

    "The running session belongs to sandbox '{name}'. Select it to stop it.":
        "Die laufende Session gehört der Sandbox '{name}'. Zum Stoppen diese "
        "auswählen.",

    # -- login guards ------------------------------------------------------
    "Open sandbox Steam": "Sandbox-Steam öffnen",
    "Close sandbox Steam?": "Sandbox-Steam schließen?",
    "Stop session": "Session stoppen",
    "Stop the session of '{name}'? The stream ends.":
        "Session von '{name}' stoppen? Der Stream endet.",
    "The sandbox Steam is open on the desktop. Close it and "
    "start the stream?":
        "Das Sandbox-Steam ist auf dem Desktop geöffnet. Schließen und den "
        "Stream starten?",
    "Could not close the sandbox Steam. Close it manually.":
        "Sandbox-Steam konnte nicht geschlossen werden. Bitte manuell schließen.",
    "Follow the client's resolution":
        "Auflösung folgt dem Client",
    "Client's resolution, the one above as fallback. sunshine keeps "
    "the first client's.":
        "Auflösung des Clients, die obige als Fallback. sunshine behält "
        "die des ersten Clients.",
    "Stop the session to switch the backend.":
        "Zum Wechseln des Backends die Session stoppen.",
    "Locked while running.": "Gesperrt, solange die Session läuft.",
    "Each backend pairs separately.": "Jedes Backend wird getrennt gepairt.",
    "Client (auto)":
        "Client (auto)",
    "Add folder …": "Ordner hinzufügen …",
    "writable": "schreibbar",
    "As ':rw': the session can change host files.":
        "Als ':rw': die Session kann Host-Dateien ändern.",
    "Choose a folder to mount into the session":
        "Ordner wählen, der in die Session gemountet wird",
    "{w}x{h}@{r} | locked until the session restarts":
        "{w}x{h}@{r} | fixiert bis zum Session-Neustart",
    "waiting for the first client …":
        "warte auf den ersten Client …",

    # -- games page ---------------------------------------------------------
    "Games": "Spiele",
    "Non-Steam games": "Nicht-Steam-Spiele",
    "Scan folders …": "Ordner durchsuchen …",
    "Scan folders": "Ordner durchsuchen",
    "Add game …": "Spiel hinzufügen …",
    "Add a game by hand …": "Spiel von Hand hinzufügen …",
    "Copy from {name} …": "Aus {name} kopieren …",
    "Copy from:": "Kopieren aus:",
    "Copy games": "Spiele kopieren",
    "Copy to sandbox": "In Sandbox kopieren",
    "Copy to sandbox …": "In Sandbox kopieren …",
    "Copy '{name}' to:": "»{name}« kopieren nach:",
    "There is no other sandbox.": "Es gibt keine andere Sandbox.",
    "No non-Steam games in this sandbox yet":
        "Noch keine Nicht-Steam-Spiele in dieser Sandbox",
    "No Steam login yet. Games appear after the first login.":
        "Noch kein Steam-Login. Spiele erscheinen nach dem ersten Login.",
    "Filter": "Filtern",
    "{n} games": "{n} Spiele",
    "{n} games | {k} need attention": "{n} Spiele | {k} brauchen Aufmerksamkeit",
    "Ready": "Bereit",
    "Path missing": "Pfad fehlt",
    "Needs login": "Login fehlt",
    "Windows | Proton": "Windows | Proton",
    "Windows | umu-run": "Windows | umu-run",
    "Name in Big Picture": "Name in Big Picture",
    "Start file": "Startdatei",
    "Windows exe": "Windows-Exe",
    "Program or script": "Programm oder Skript",
    "Browse …": "Durchsuchen …",
    "Arguments": "Argumente",
    "optional": "optional",
    "Working folder": "Arbeitsordner",
    "folder of the start file": "Ordner der Startdatei",
    "Compat tool": "Compat-Tool",
    "Sandbox default ({tool})": "Standard der Sandbox ({tool})",
    "Wine prefix": "Wine-Präfix",
    "WINEPREFIX, e.g. ~/Games/SomeGame/pfx": "WINEPREFIX, z. B. ~/Games/SomeGame/pfx",
    "Folders in the session": "Ordner in der Session",
    "Folder": "Ordner",
    "Origin": "Herkunft",
    "Access": "Zugriff",
    "read": "lesen",
    "write": "schreiben",
    "from start file": "aus der Startdatei",
    "from working folder": "aus dem Arbeitsordner",
    "from prefix": "aus dem Präfix",
    "added": "hinzugefügt",
    "Remove folder": "Ordner entfernen",
    "From the start file, working folder or prefix: always mounted.":
        "Aus Startdatei, Arbeitsordner oder Präfix: immer eingebunden.",
    "Read: writes stay in the sandbox. Write: changes reach the host.":
        "Lesen: Schreibzugriffe bleiben in der Sandbox. Schreiben: "
        "Änderungen erreichen den Host.",
    "Environment": "Umgebung",
    "Variable": "Variable",
    "Value": "Wert",
    "Add variable": "Variable hinzufügen",
    "Remove variable": "Variable entfernen",
    "${HOST_HOME} is your home on the desktop, ${SANDBOX_HOME} the sandbox's home in the session "
    "($HOME there).":
        "${HOST_HOME} ist dein Home auf dem Desktop, ${SANDBOX_HOME} das Home der Sandbox in der "
        "Session (dort $HOME).",
    "Desktop and session": "Desktop und Session",
    "Warn if this runs on the desktop": "Warnen, wenn das auf dem Desktop läuft",
    "process pattern (regex), e.g. [g]ame[.]exe":
        "Prozessmuster (Regex), z. B. [g]ame[.]exe",
    "Start with the session": "Mit der Session starten",
    "Artwork": "Bilder",
    "Cover 2:3": "Cover 2:3",
    "Wide 92:43": "Breit 92:43",
    "Hero 96:31": "Hero 96:31",
    "Click to pick, drop a picture, right-click to remove.":
        "Klicken zum Auswählen, Bild hineinziehen, Rechtsklick zum Entfernen.",
    "Pictures (*.png *.jpg *.jpeg)": "Bilder (*.png *.jpg *.jpeg)",
    "Remove picture": "Bild entfernen",
    "Save": "Speichern",
    "Remove": "Entfernen",
    "Remove game": "Spiel entfernen",
    "Remove '{name}' from this sandbox? Game files stay.":
        "'{name}' aus dieser Sandbox entfernen? Die Spieldateien "
        "bleiben.",
    "Unsaved changes": "Ungespeicherte Änderungen",
    "Discard the changes to this game?": "Änderungen an diesem Spiel verwerfen?",
    "Not saved": "Nicht gespeichert",
    "A game needs a name and a start file.":
        "Ein Spiel braucht einen Namen und eine Startdatei.",
    "New shortcut id": "Neue Verknüpfungs-ID",
    "Steam then sees a new game: play time and Steam Input layout reset; "
    "prefix and saves move along. Save anyway?":
        "Steam sieht dann ein neues Spiel: Spielzeit und "
        "Steam-Input-Layout werden zurückgesetzt; Präfix und Spielstände "
        "wandern mit. Trotzdem speichern?",
    "'{other}' starts with the session now. Start '{name}' instead?":
        "»{other}« startet bisher mit der Session. Stattdessen »{name}« starten?",
    "Folders:": "Ordner:",
    "+ Folder": "+ Ordner",
    "Remove this folder from the scan": "Diesen Ordner nicht mehr durchsuchen",
    "Remove folder {path}": "Ordner {path} entfernen",
    "Folder with games": "Ordner mit Spielen",
    "Add a folder that holds your games.": "Füge einen Ordner mit deinen Spielen hinzu.",
    "Scanning …": "Durchsuche …",
    "Scan failed: {msg}": "Durchsuchen fehlgeschlagen: {msg}",
    "Starts with": "Startet mit",
    "Kind": "Art",
    "Note": "Hinweis",
    "Already in this sandbox": "Schon in dieser Sandbox",
    "Nothing to start found": "Nichts Startbares gefunden",
    "Cover in folder": "Cover im Ordner",
    "{n} more exe": "{n} weitere Exe",
    "Also a Linux build here": "Auch ein Linux-Build vorhanden",
    "Looks like an installer": "Sieht nach Installer aus",
    "{n} folder(s) found.": "{n} Ordner gefunden.",
    "Show ignored": "Ignorierte zeigen",
    "Select all": "Alle auswählen",
    "Select none": "Keine auswählen",
    "Add games": "Spiele hinzufügen",
    "Add {n} game(s)": "{n} Spiel(e) hinzufügen",
    "Cancel": "Abbrechen",
    "Game running on the desktop": "Spiel läuft auf dem Desktop",
    "<b>{name}</b> runs on the desktop; running it twice can damage "
    "its shared prefix or saves.":
        "<b>{name}</b> läuft auf dem Desktop; ein zweiter Start kann das "
        "gemeinsame Präfix oder die Spielstände beschädigen.",
    "Process {pid}, pattern <code>{pattern}</code>":
        "Prozess {pid}, Muster <code>{pattern}</code>",
    "If started anyway, its saves are not synced during that session.":
        "Startest du trotzdem, werden seine Spielstände in dieser Session nicht abgeglichen.",
    "Start anyway": "Trotzdem starten",
    "Check again": "Erneut prüfen",

    # -- games page: save sync -------------------------------------------
    "Saves": "Spielstände",
    "Saves differ": "Konflikt",
    "Saves differ: host {host} | {sandbox} {time}":
        "Spielstände weichen ab: Host {host} | {sandbox} {time}",
    "Both sides changed. Until you choose, the sandbox plays its own "
    "copy.":
        "Beide Seiten haben sich geändert. Bis zur Wahl spielt die Sandbox "
        "ihre eigene Kopie.",
    "Keep host": "Host behalten",
    "Keep {sandbox}": "{sandbox} behalten",
    "The other state stays as a snapshot.": "Der andere Stand bleibt als Snapshot erhalten.",
    "Keeping {side} at the next session start.":
        "{side} wird beim nächsten Session-Start behalten.",
    "Saves differ: open the game to choose.":
        "Spielstände unterscheiden sich: das Spiel öffnen, um zu wählen.",
    "host": "Host",
    "never": "nie",
    "● Conflict": "● Konflikt",
    "Synced {time}": "Abgeglichen {time}",
    "Not synced yet": "Noch nicht abgeglichen",
    "Save folder on the host": "Spielstandordner auf dem Host",
    "folder on the host, e.g. ~/.local/share/SomeGame":
        "Ordner auf dem Host, z. B. ~/.local/share/SomeGame",
    "Save folder in the session": "Spielstandordner in der Session",
    "derived from the host folder": "aus dem Host-Ordner abgeleitet",
    "Remove folder pair": "Ordnerpaar entfernen",
    "Find save folder …": "Speicherordner suchen …",
    "Add folder pair": "Paar hinzufügen",
    "Sync now": "Jetzt abgleichen",
    "Sync ended games and apply a pending choice.":
        "Beendete Spiele abgleichen und eine ausstehende Wahl anwenden.",
    "Linux games: choose the folder with Browse …":
        "Linux-Spiele: Ordner mit »Durchsuchen …« wählen",
    "Lists the user folders of a Wine prefix, newest first":
        "Listet die Benutzerordner eines Wine-Präfix, neueste zuerst",
    "Fix the save folders first": "Erst die Spielstandordner korrigieren",
    "Synced at game start and end; snapshot before every overwrite.":
        "Abgleich bei Spielstart und -ende; Snapshot vor jedem "
        "Überschreiben.",
    "Running in the session since {time}": "Läuft in der Session seit {time}",
    "The sync after the game ended failed: {error}":
        "Der Abgleich nach Spielende ist fehlgeschlagen: {error}",
    "Pending: keep {side} at the next session start":
        "Vorgemerkt: {side} behalten beim nächsten Session-Start",
    "Save folder {n}: {path} is created at the next session start":
        "Spielstandordner {n}: {path} wird beim nächsten Session-Start angelegt",
    "Save folder {n}: waits for the host Wine prefix (no drive_c yet)":
        "Spielstand-Ordner {n}: wartet auf das Wine-Präfix des Hosts (noch "
        "kein drive_c)",
    "Save folder {n}: {path} {reason}": "Spielstandordner {n}: {path} {reason}",
    "Working …": "Läuft …",
    "Save sync": "Spielstand-Abgleich",
    "Last {n} kept.": "Letzte {n} bleiben erhalten.",
    "{side}, kept for the open conflict": "{side}, aufbewahrt für den offenen Konflikt",
    "{side}, at a conflict": "{side}, bei einem Konflikt",
    "{side}, before it was overwritten": "{side}, vor dem Überschreiben",
    "{side}, before a restore": "{side}, vor einer Wiederherstellung",
    "Restore": "Wiederherstellen",
    "Restore snapshot": "Snapshot wiederherstellen",
    "Restore {when} into {side}? The current state is snapshotted "
    "first.":
        "{when} nach {side} wiederherstellen? Der aktuelle Stand wird "
        "zuerst als Snapshot gesichert.",
    "Find save folder: {name}": "Speicherordner suchen: {name}",
    "Prefix to scan": "Zu durchsuchendes Präfix",
    "Other prefix …": "Anderes Präfix …",
    "Host | {path} (the entry's prefix)": "Host | {path} (Präfix des Eintrags)",
    "Folder in the prefix": "Ordner im Präfix",
    "Files": "Dateien",
    "Changed": "Geändert",
    "Hidden: Wine defaults, caches, empty folders.":
        "Ausgeblendet: Wine-Standards, Caches, leere Ordner.",
    "No Wine prefix yet, the first start creates it. Use Other prefix … or "
    "set the folders by hand.":
        "Noch kein Wine-Präfix, der erste Start legt es an. »Anderes "
        "Präfix …« wählen oder die Ordner von Hand setzen.",
    "{path} is no Wine prefix: it has no drive_c/users.":
        "{path} ist kein Wine-Präfix: drive_c/users fehlt.",
    "No folder with files in this prefix's user folders.":
        "Kein Ordner mit Dateien in den Benutzerordnern dieses Präfix.",
    "{path} (kept)": "{path} (bleibt)",
    "not set: choose it with Browse … in the editor":
        "nicht gesetzt: im Editor mit »Durchsuchen …« wählen",
    "Use this folder": "Diesen Ordner verwenden",
    # Web service (Setup page card, startup question)
    "Web service": "Webdienst",
    "Web service enabled.": "Webdienst eingeschaltet.",
    "Desktop entries updated.": "Startmenü- und Autostart-Eintrag aktualisiert.",
    "Web service disabled.": "Webdienst ausgeschaltet.",
    "Web service: {e}": "Webdienst: {e}",
    "LAN devices sign in with a one-time code.":
        "Geräte im LAN melden sich mit einem Einmalcode an.",
    "Run the web service": "Webdienst ausführen",
    "Not decided.": "Nicht entschieden.",
    "Off.": "Aus.",
    "Running.": "Läuft.",
    "On, not running: see the web checks.": "An, läuft nicht: siehe Web-Prüfungen.",
    "Add device": "Gerät hinzufügen",
    "Open on the new device. Single use, valid until {time}.":
        "Auf dem neuen Gerät öffnen. Einmalig, gültig bis {time}.",
    "Signed-in devices": "Angemeldete Geräte",
    "No devices signed in.": "Keine Geräte angemeldet.",
    "Revoke": "Abmelden",
    "Enable the web service for browser and client control from the "
    "LAN?":
        "Webdienst für Browser- und Client-Steuerung im LAN aktivieren?",
    # Web UI shell and sign-in pages
    "Back to Play": "Zurück zu Spielen",
    "Manage": "Verwalten",
    "The host does not answer.": "Der Host antwortet nicht.",
    "Code": "Code",
    "Sign in": "Anmelden",
    "Add this device": "Dieses Gerät hinzufügen",
    "podstage at {host}": "podstage auf {host}",
    "podstage on {host}": "podstage auf {host}",
    "Wrong code.": "Falscher Code.",
    "Code expired or used. Create a new invite on the host.":
        "Code abgelaufen oder schon benutzt. Am Host einen neuen Code erzeugen.",
    "Device name: 1 to 40 characters.": "Gerätename: 1 bis 40 Zeichen.",
    "Sign-in failed ({status}).": "Anmeldung fehlgeschlagen ({status}).",
    # Web Play
    "ready": "bereit",
    "running": "läuft",
    "starting": "startet",
    "start failed": "Start fehlgeschlagen",
    "not running": "läuft nicht",
    "blocked": "blockiert",
    "not set up": "nicht eingerichtet",
    "no login": "kein Login",
    "Steam open on the desktop": "Steam auf dem Desktop offen",
    "game runs on the desktop": "Spiel läuft auf dem Desktop",
    "udev rules outdated": "udev-Regeln veraltet",
    "Start without the taken-over games": "Ohne die übernommenen Spiele starten",
    "image missing": "Image fehlt",
    "busy": "beschäftigt",
    "chosen at start": "beim Start gewählt",
    "Auto": "Auto",
    "Open": "Öffnen",
    "Select": "Auswählen",
    "Back": "Zurück",
    "hold: Stop session": "halten: Session stoppen",
    "New sandbox": "Neue Sandbox",
    "Create": "Anlegen",
    "Later": "Später",
    "Sandbox {name} created.": "Sandbox {name} angelegt.",
    "Steam login for {name}": "Steam-Login für {name}",
    "Close Steam and start the login": "Steam schließen und Login starten",
    "Continue anyway": "Trotzdem fortfahren",
    "Close desktop Steam and continue": "Desktop-Steam schließen und fortfahren",
    "Continue with your library": "Weiter mit deiner Bibliothek",
    "The login session is no longer running.": "Die Login-Session läuft nicht mehr.",
    "Steam has no login yet.": "Steam hat noch keine Anmeldung.",
    "Host unreachable": "Host nicht erreichbar",
    "Try now": "Jetzt versuchen",
    "Trying …": "Versuche …",
    "{host}, next try in {s} s": "{host}, nächster Versuch in {s} s",
    "Try again": "Erneut versuchen",
    "Another start or stop is running on the host. Try again when it ends.":
        "Auf dem Host läuft schon ein Start oder Stopp. Danach erneut "
        "versuchen.",
    "Checked. The reasons above still apply.":
        "Geprüft. Die Gründe oben gelten weiter.",
    "Resolution: {value}": "Auflösung: {value}",
    "Starting the session …": "Starte die Session …",
    "Checking that the session runs …": "Prüfe, ob die Session läuft …",
    "Starting the Steam login …": "Starte den Steam-Login …",
    "B leaves this screen; the start goes on.":
        "B verlässt diese Ansicht, der Start läuft weiter.",
    "The session did not start.": "Die Session ist nicht gestartet.",
    "The Steam login did not start.": "Der Steam-Login ist nicht gestartet.",
    "The session did not stop.": "Die Session hat nicht gestoppt.",
    "Last log lines": "Letzte Logzeilen",
    "Stopping …": "Stoppe …",
    "Hold to stop {name}": "Halten, um {name} zu stoppen",
    "No game running": "Kein Spiel läuft",
    "Choose in Moonlight: {name}": "In Moonlight wählen: {name}",
    "Open in Moonlight": "In Moonlight öffnen",
    "A device waits for pairing: {names}":
        "Ein Gerät wartet aufs Pairing: {names}",
    "{name} is streaming right now.": "{name} streamt gerade.",
    "Since {time}.": "Seit {time}.",
    "View {name}": "{name} ansehen",
    "Pair a device": "Gerät pairen",
    "Pair this device": "Dieses Gerät pairen",
    "Select {name} in Moonlight and enter the PIN it shows.":
        "In Moonlight {name} wählen und die angezeigte PIN eingeben.",
    "Pointer: {mode}": "Zeiger: {mode}",
    "Taps hit windows.": "Tippen trifft Fenster.",
    "Library ready: {n} games": "Bibliothek bereit: {n} Spiele",
    "Steam Input: set {name}'s right trackpad to As mouse.":
        "Steam Input: bei {name} das rechte Trackpad auf Als Maus stellen.",
    "Your Steam Input layout was kept: set its right trackpad to As mouse.":
        "Dein Steam-Input-Layout bleibt: dort das rechte Trackpad auf Als Maus stellen.",
    "Steam lists the shortcut as {name}.": "Steam führt die Verknüpfung als {name}.",
    "Steam account {account}: shortcuts.vdf left untouched.":
        "Steam-Konto {account}: shortcuts.vdf unverändert gelassen.",
    "Then confirm Moonlight's dialog with A.":
        "Danach den Dialog in Moonlight mit A bestätigen.",
    "Waiting requests": "Wartende Anfragen",
    "Unnamed device": "Unbenanntes Gerät",
    "Delete": "Löschen",
    "Pairing …": "Pairing läuft …",
    "Waiting for Moonlight's request …": "Warte auf die Anfrage von Moonlight …",
    "Paired. Moonlight can stream now.": "Gepairt. Moonlight kann jetzt streamen.",
    "Pairing did not complete. Start it again in Moonlight.":
        "Pairing nicht abgeschlossen. In Moonlight neu starten.",
    "No pairing request arrived. Select the host in Moonlight first.":
        "Keine Pairing-Anfrage angekommen. Zuerst den Host in Moonlight wählen.",
    "Enter the four digits Moonlight shows.":
        "Die vier Ziffern eingeben, die Moonlight zeigt.",
    # Web Manage: shell, Session page
    "Devices": "Geräte",
    "No sandbox yet.": "Noch keine Sandbox.",
    "Reconnect gamepads": "Gamepads neu verbinden",
    "Maximum bitrate": "Maximale Bitrate",
    "0: as Moonlight requests": "0: wie Moonlight anfragt",
    "Show web UI login": "Web-UI-Login zeigen",
    "Hide web UI login": "Web-UI-Login verbergen",
    "Keyboard variant": "Tastaturvariante",
    "The start gates kept changing. Try again.":
        "Die Startbedingungen haben sich laufend geändert. Erneut versuchen.",
    # Deck client
    "Start with a letter or digit.": "Mit einem Buchstaben oder einer Ziffer beginnen.",
    "A start is running. Quit once it has ended.":
        "Ein Start läuft. Erst nach seinem Ende beenden.",
    "Connecting to the stream …": "Verbinde mit dem Stream …",
    "Checking the session on the host …": "Prüfe die Session auf dem Host …",
    "Choose a resolution": "Auflösung wählen",
    "Connect": "Verbinden",
    "Continue playing": "Weiterspielen",
    "Device: {device}": "Gerät: {device}",
    "Downloading the update …": "Lade das Update …",
    "Downloading the update … {pct} %": "Lade das Update … {pct} %",
    "Host has {host}, this client {own}.": "Der Host hat {host}, dieser Client {own}.",
    "Host: {host}": "Host: {host}",
    "Menu": "Menü",
    "Moonlight gets no answer from the host's stream.":
        "Moonlight bekommt keine Antwort vom Stream des Hosts.",
    "Moonlight is missing. Set it up in Desktop Mode.":
        "Moonlight fehlt. Im Desktop-Modus einrichten.",
    "Other host": "Anderer Host",
    "PIN {pin}": "PIN {pin}",
    "Pairing did not complete. Try again.":
        "Pairing nicht abgeschlossen. Erneut versuchen.",
    "Moonlight still has the older host {name} at this address. Select it in Moonlight, "
    "choose 'Delete PC', then try again.":
        "Moonlight kennt unter dieser Adresse noch den älteren Host {name}. In Moonlight "
        "auswählen, 'PC löschen' wählen und erneut versuchen.",
    "Quit": "Beenden",
    "Enter PIN {pin} at the host.": "PIN {pin} am Host eingeben.",
    "Sign out": "Abmelden",
    "The host named no network address for the stream.":
        "Der Host hat keine Netzwerkadresse für den Stream genannt.",
    "The host refused: {detail}": "Der Host hat abgelehnt: {detail}",
    "The session keeps running.": "Die Session läuft weiter.",
    "Still starting on the host.": "Startet noch auf dem Host.",
    "Still stopping on the host.": "Stoppt noch auf dem Host.",
    "The session ended on the host.": "Die Session wurde auf dem Host beendet.",
    "Signed in. Starting your library …": "Angemeldet. Starte deine Bibliothek …",
    "Steam is getting ready. The first start can take several minutes.":
        "Steam wird vorbereitet. Der erste Start kann einige Minuten dauern.",
    "Steam is still not ready. Connect when the preview shows Steam.":
        "Steam ist noch nicht bereit. Verbinde dich, sobald die Vorschau Steam zeigt.",
    "The stream did not start.": "Der Stream ist nicht gestartet.",
    "The stream ended with an error.": "Der Stream wurde mit einem Fehler beendet.",
    "The update failed: {error}": "Das Update ist fehlgeschlagen: {error}",
    "The update failed: launch.sh is missing. Start the downloaded client once.":
        "Das Update ist fehlgeschlagen: launch.sh fehlt. Den heruntergeladenen Client einmal "
        "starten.",
    "This client is not signed in to a host.":
        "Dieser Client ist bei keinem Host angemeldet.",
    "Update": "Update",
    "Update now": "Jetzt aktualisieren",
    "Update to {version}": "Auf {version} aktualisieren",
    "The host has no update for this client now.":
        "Der Host hat gerade kein Update für diesen Client.",
    "Version: {version}": "Version: {version}",
    # Deck client: first-run assistant
    "Address": "Adresse",
    "Client placed in {dir}": "Client liegt in {dir}",
    "Client placed in {dir}, with a menu entry": "Client liegt in {dir}, mit Menüeintrag",
    "Steam shortcut skipped: Steam runs as a flatpak":
        "Steam-Verknüpfung übersprungen: Steam läuft als Flatpak",
    "Start podstage client from the application menu.":
        "podstage client über das Anwendungsmenü starten.",
    "{name} is in Steam's library and the application menu.":
        "{name} steht in der Steam-Bibliothek und im Anwendungsmenü.",
    "Closing Steam and writing the shortcut …": "Beende Steam und schreibe die Verknüpfung …",
    "Create the Steam shortcut": "Steam-Verknüpfung anlegen",
    "Done": "Fertig",
    "Enter a device name.": "Einen Gerätenamen eingeben.",
    "Enter the code.": "Den Code eingeben.",
    "Enter the host's address.": "Die Adresse des Hosts eingeben.",
    "Find or install Moonlight": "Moonlight finden oder installieren",
    "Find the host and sign in": "Host finden und anmelden",
    "Host address": "Host-Adresse",
    "Hosts found:": "Gefundene Hosts:",
    "Install Moonlight": "Moonlight installieren",
    "Installing Moonlight …": "Installiere Moonlight …",
    "Looking for Moonlight …": "Suche Moonlight …",
    "Install failed.": "Installation fehlgeschlagen.",
    "Moonlight found": "Moonlight gefunden",
    "Moonlight installed": "Moonlight installiert",
    "Moonlight is missing.": "Moonlight fehlt.",
    "Moonlight is missing. Install it from Flathub for this user?":
        "Moonlight fehlt. Von Flathub für diesen Benutzer installieren?",
    "No Steam account found. Sign in to Steam once, then try again.":
        "Kein Steam-Konto gefunden. Einmal bei Steam anmelden, dann erneut versuchen.",
    "No host found. Enter its address.": "Kein Host gefunden. Seine Adresse eingeben.",
    "Not a host address: {address}": "Keine Host-Adresse: {address}",
    "OK": "OK",
    "Place the client in {dir}": "Client nach {dir} legen",
    "Placing the client …": "Lege den Client ab …",
    "Search again": "Erneut suchen",
    "Searching for hosts …": "Suche Hosts …",
    "Set up podstage": "podstage einrichten",
    "Signed in to {host}": "Angemeldet bei {host}",
    "Signing in …": "Melde an …",
    "Start Steam again": "Steam wieder starten",
    "Set it up in Desktop Mode: start the downloaded client.":
        "Im Desktop-Modus einrichten: den heruntergeladenen Client starten.",
    "Steam did not close within a minute. Close it and try again.":
        "Steam hat sich nicht innerhalb einer Minute beendet. Steam beenden und "
        "erneut versuchen.",
    "Steam is closed briefly for this.": "Dafür wird Steam kurz beendet.",
    "Steam is starting.": "Steam startet.",
    "Steam shortcut added through Steam, without artwork":
        "Steam-Verknüpfung über Steam angelegt, ohne Bilder",
    "Steam shortcut created": "Steam-Verknüpfung angelegt",
    "{name} is in Steam's library under Non-Steam.":
        "{name} steht in der Steam-Bibliothek unter Nicht-Steam.",
    "Switch to Gaming Mode and start {name} from the library.":
        "In den Gaming-Modus wechseln und {name} aus der Bibliothek starten.",
    "The client could not be placed: {error}":
        "Der Client ließ sich nicht ablegen: {error}",
    "The code has 6 characters.": "Der Code hat 6 Zeichen.",
    "The install was cancelled.": "Die Installation wurde abgebrochen.",
    "flatpak is missing: install Moonlight by hand.":
        "flatpak fehlt: Moonlight von Hand installieren.",
    "Install failed: {line}": "Installation fehlgeschlagen: {line}",
    "No Steam found. Install Steam, then try again.":
        "Kein Steam gefunden. Steam installieren, dann erneut versuchen.",
    "Leave a stream: L1+R1+Select+Start.": "Stream verlassen: L1+R1+Select+Start.",
    "Paste": "Einfügen",
    "The shortcut was not written: {error}":
        "Die Verknüpfung wurde nicht geschrieben: {error}",
    "Not started from an AppImage: nothing to place.":
        "Nicht als AppImage gestartet: nichts abzulegen.",
    "podstage was not started through its Steam shortcut.":
        "podstage wurde nicht über seine Steam-Verknüpfung gestartet.",
    "{address} is not a podstage host.": "{address} ist kein podstage-Host.",
    # Web: hint pass
    "Applies after a reload; desktop app after a restart.":
        "Gilt nach dem Neuladen; die Desktop-App nach ihrem Neustart.",
    "Steam is running on the host.": "Steam läuft am Host.",
    "Steam opens on the host's screen ({home}). Log in, confirm Steam Guard, quit Steam.":
        "Steam öffnet sich am Bildschirm des Hosts ({home}). Anmelden, Steam Guard bestätigen, "
        "Steam beenden.",
    "Stopping the web service closes it.": "Wird der Webdienst beendet, schließt Steam.",
    "Log in on the host's screen, then quit Steam.":
        "Am Bildschirm des Hosts anmelden, dann Steam beenden.",
    "Renaming keeps the directory and pairings.":
        "Umbenennen behält Verzeichnis und Kopplungen.",
    "No client package: podstage web fetch-client":
        "Kein Client-Paket: podstage web fetch-client",
    "Client code, valid until {time}. Signs in as '{name}'.":
        "Client-Code, gültig bis {time}. Meldet sich als »{name}« an.",
    "Start file, working folder and prefix are mounted already. One folder per "
    "line; ':rw' to write.":
        "Startdatei, Arbeitsordner und Präfix sind schon eingebunden. Ein "
        "Ordner pro Zeile; ':rw' zum Schreiben.",
    "Up to {size}": "Bis {size}",
    "Desktop file. Save creates this sandbox's copy.":
        "Datei des Desktops. Speichern legt die Kopie dieser Sandbox an.",
    "Get a code: Add device on the host.":
        "Code erzeugen: Gerät hinzufügen am Host.",
    "Moonlight picks bitrate and codec; the maximum only caps it.":
        "Moonlight wählt Bitrate und Codec; das Maximum ist nur eine Obergrenze.",
    # Web Sandboxes page
    "Sandbox {name} discarded.": "Sandbox {name} verworfen.",
    "Another maintenance job is running on the host. Try again when it ends.":
        "Auf dem Host läuft gerade eine andere Wartungsaufgabe. Erneut versuchen, "
        "wenn sie fertig ist.",
    "Measure": "Messen",
    "Steam login (streamed)": "Steam-Login (gestreamt)",
    "automatic": "automatisch",
    "clearing overlay …": "Overlay wird geleert …",
    "deleting …": "wird gelöscht …",
    "measuring …": "wird gemessen …",
    # Web invite page: Deck install
    "Install client": "Client installieren",
    "Or in a console:": "Oder in einer Konsole:",
    "Linux / Steam Deck (Desktop Mode)": "Linux / Steam Deck (Desktop-Modus)",
    "Use the client or this browser: the code works once.":
        "Client oder dieser Browser: Der Code gilt nur einmal.",
    "Make it executable, then start it.": "Ausführbar machen, dann starten.",
    "Use this browser instead": "Stattdessen diesen Browser verwenden",
    # Web Setup page
    "Copied.": "Kopiert.",
    "Copy": "Kopieren",
    "Listen on": "Erreichbar über",
    "Mark as applied": "Als ausgeführt markieren",
    "Mouse and keyboard input (sunshine)":
        "Maus- und Tastatur-Eingabe (sunshine)",
    "Move": "Verschieben",
    "Move every sandbox to {path}?": "Alle Sandboxes nach {path} verschieben?",
    "Move sandboxes?": "Sandboxes verschieben?",
    "Move …": "Verschieben …",
    "Network": "Netzwerk",
    "New location (absolute path)": "Neuer Ort (absoluter Pfad)",
    "Recorded as applied.": "Als ausgeführt vermerkt.",
    "Run as root on the host:": "Auf dem Host als root ausführen:",
    "Saved.": "Gespeichert.",
    "Saved. Applies after a restart of the web service.":
        "Gespeichert. Gilt nach einem Neustart des Webdienstes.",
    "Selected. Copy with Ctrl+C.": "Markiert. Mit Strg+C kopieren.",
    "Show commands": "Befehle zeigen",
    "The removal starts on the host in {s} s and ends this page. "
    "Its log: journalctl --user -u {unit}":
        "Das Entfernen beginnt auf dem Host in {s} s und beendet diese Seite. "
        "Sein Log: journalctl --user -u {unit}",
    "The uninstall is already scheduled.": "Die Deinstallation ist schon angesetzt.",
    "Then run as root on the host:": "Danach auf dem Host als root ausführen:",
    "This computer only": "Nur dieser Rechner",
    "Uninstall": "Deinstallieren",
    # takeover from the desktop
    "Take over from the desktop": "Vom Desktop übernehmen",
    "Take over from the desktop …": "Vom Desktop übernehmen …",
    "Take over": "Übernehmen",
    "Desktop Steam shortcuts to Windows games. Folder and prefix are used "
    "in place.":
        "Desktop-Steam-Verknüpfungen zu Windows-Spielen. Ordner und "
        "Präfix werden direkt genutzt.",
    "State": "Status",
    "(none set)": "(keins gesetzt)",
    "ready, needs library_rw": "bereit, braucht library_rw",
    "never started on the desktop": "auf dem Desktop nie gestartet",
    "compat tool {tool} not installed": "Compat-Tool {tool} nicht installiert",
    "already taken over": "bereits übernommen",
    "Reading the desktop shortcuts …": "Desktop-Verknüpfungen werden gelesen …",
    "Reading the desktop shortcuts failed: {msg}":
        "Lesen der Desktop-Verknüpfungen fehlgeschlagen: {msg}",
    "1 other shortcut is not a Windows game.":
        "1 weitere Verknüpfung ist kein Windows-Spiel.",
    "{n} other shortcuts are not Windows games.":
        "{n} weitere Verknüpfungen sind keine Windows-Spiele.",
    "No desktop shortcut starts a Windows game.":
        "Keine Desktop-Verknüpfung startet ein Windows-Spiel.",
    "Nothing to take over.": "Nichts zu übernehmen.",
    "Reading {name} …": "{name} wird gelesen …",
    "Reading {name} failed: {msg}": "Lesen von {name} fehlgeschlagen: {msg}",
    "Starts": "Startet",
    "MO2 window": "MO2-Fenster",
    "Shared prefix": "Geteiltes Präfix",
    "The desktop's prefix, used in place.": "Das Präfix des Desktops, direkt genutzt.",
    "Detach": "Lösen",
    "Detach the shared prefix": "Geteiltes Präfix lösen",
    "The sandbox then starts an empty prefix of its own.":
        "Die Sandbox startet dann ein leeres eigenes Präfix.",
    "This game uses an official Proton. Switch this sandbox to library_rw?":
        "Dieses Spiel nutzt ein offizielles Proton. Diese Sandbox auf "
        "library_rw umstellen?",
    "Not taken over: needs library_rw.": "Nicht übernommen: braucht library_rw.",
    "Filled from the desktop shortcut.": "Aus dem Desktop-Shortcut übernommen.",
    "From the desktop shortcut. Save also switches to library_rw.":
        "Vom Desktop-Shortcut. Speichern schaltet auch auf library_rw um.",
    "Wine writes here: always mounted for writing":
        "Wine schreibt hier: immer mit Schreibzugriff eingebunden",
    "Not copied: {names}. They need library_rw in {sandbox}.":
        "Nicht kopiert: {names}. Sie brauchen library_rw in {sandbox}.",
    "Own copies in this sandbox": "Eigene Kopien in dieser Sandbox",
    "Add file …": "Datei hinzufügen …",
    "Used instead of the desktop files from the next session start.":
        "Ab dem nächsten Session-Start statt der Desktop-Dateien "
        "genutzt.",
    "Remove own copy": "Eigene Kopie entfernen",
    "gone on the desktop": "auf dem Desktop nicht mehr vorhanden",
    "not applied, a link or a folder on the desktop":
        "nicht angewendet, auf dem Desktop ein Link oder Ordner",
    "changed {date}": "geändert {date}",
    "Its folder is not shared live in the session":
        "Ihr Ordner ist in der Session nicht live geteilt",
    "{path} is listed already.": "{path} ist schon aufgeführt.",
    "not copied yet": "noch nicht kopiert",
    "Edit": "Bearbeiten",
    "Reset from desktop": "Vom Desktop zurücksetzen",
    "Save the game first": "Zuerst das Spiel speichern",
    "Copying failed: {msg}": "Kopieren fehlgeschlagen: {msg}",
    "No application opens {path}.": "Keine Anwendung öffnet {path}.",
    "Copy the desktop's {name} over this sandbox's copy? The sandbox's "
    "changes to it are lost.":
        "{name} des Desktops über die Kopie dieser Sandbox kopieren? Die "
        "Änderungen der Sandbox daran gehen verloren.",
    "Remove {name} from the own copies? Save deletes this sandbox's copy; "
    "the desktop file stays.":
        "{name} aus den eigenen Kopien entfernen? Speichern löscht die Kopie "
        "dieser Sandbox; die Datei des Desktops bleibt.",
    "The shared prefix is always checked.": "Das geteilte Präfix wird immer geprüft.",
    "Shared prefix: saves are the desktop's, no sync":
        "Geteiltes Präfix: Spielstände sind die des Desktops, kein Abgleich",
    "Desktop": "Desktop",
    # takeover from the folder scan
    "Desktop shortcuts: {reason}": "Desktop-Verknüpfungen: {reason}",
    "Desktop shortcut: take over": "Desktop-Verknüpfung: übernehmen",
    "Desktop shortcut: take over (needs library_rw)":
        "Desktop-Verknüpfung: übernehmen (braucht library_rw)",
    "Desktop shortcut: {state}": "Desktop-Verknüpfung: {state}",
    "Official Proton: {names}. Switch this sandbox to library_rw?":
        "Offizielles Proton: {names}. Diese Sandbox auf library_rw umstellen?",
    "Not added": "Nicht hinzugefügt",
    "Shared with the desktop: folder {folder}, prefix {prefix}":
        "Mit dem Desktop geteilt: Ordner {folder}, Präfix {prefix}",
    "Shared with the desktop: folders {folders}, prefix {prefix}":
        "Mit dem Desktop geteilt: Ordner {folders}, Präfix {prefix}",
    "Compat tool: {tool}  Starts: {start}": "Compat-Tool: {tool}  Startet: {start}",
    "Compat tool: {tool}  Starts: {start} (through MO2)":
        "Compat-Tool: {tool}  Startet: {start} (über MO2)",
    "Compat tool: {tool}  Starts: the MO2 window":
        "Compat-Tool: {tool}  Startet: das MO2-Fenster",
    "Own copy in this sandbox: {files}": "Eigene Kopie in dieser Sandbox: {files}",
    "Take over also switches this sandbox to library_rw.":
        "Übernehmen stellt diese Sandbox auch auf library_rw um.",
    "Never run it on both sides at once.":
        "Nie auf beiden Seiten gleichzeitig ausführen.",
    # desktop Steam and desktop games around a session
    "Process {pid} uses the shared prefix <code>{prefix}</code>":
        "Prozess {pid} nutzt das geteilte Präfix <code>{prefix}</code>",
    "Started anyway, this game is left out of the session.":
        "Startest du trotzdem, fehlt dieses Spiel in der Session.",
    "Desktop Steam is running": "Desktop-Steam läuft",
    "Desktop Steam uses the same account: taken-over games fail while both "
    "run.":
        "Desktop-Steam nutzt dasselbe Konto: übernommene Spiele "
        "scheitern, solange beide laufen.",
    "Leaves the taken-over games out of this session.":
        "Lässt die übernommenen Spiele in dieser Session aus.",
    "Close desktop Steam and start": "Desktop-Steam schließen und starten",
    "Always close": "Immer schließen",
    "Also for remote starts, without asking": "Auch bei Starts aus der Ferne, ohne Nachfrage",
    "Could not close desktop Steam. Close it manually.":
        "Desktop-Steam konnte nicht geschlossen werden. Bitte manuell schließen.",
    "Desktop Steam uses the same account: restart it after the session.":
        "Desktop-Steam nutzt dasselbe Konto: nach der Session neu "
        "starten.",
    "{name} also runs on the desktop. Quit one side.":
        "{name} läuft auch auf dem Desktop. Eine Seite beenden.",
    # web Games page: takeover and own copies
    "{names} use the desktop's game folder and Wine prefix in place.":
        "{names} nutzen Spielordner und Wine-Präfix des Desktops an Ort und "
        "Stelle.",
    "{name} is larger than {size}: edit it on the host.":
        "{name} ist größer als {size}: auf dem Host bearbeiten.",
    "{name} is no text file: edit it on the host.":
        "{name} ist keine Textdatei: auf dem Host bearbeiten.",
    # web Games page
    "'{name}' removed.": "'{name}' entfernt.",
    "Add game": "Spiel hinzufügen",
    "Copy from …": "Kopieren aus …",
    "Folders the host shares": "Ordner, die der Host freigibt",
    "Host folder": "Ordner auf dem Host",
    "Icon": "Icon",
    "Not allowed: {msg}": "Nicht erlaubt: {msg}",
    "Nothing here.": "Hier ist nichts.",
    "Only the first entries are shown.": "Nur die ersten Einträge werden gezeigt.",
    "Path in the session": "Pfad in der Session",
    "Pick …": "Auswählen …",
    "Reset": "Zurücksetzen",
    "Sandbox default": "Standard der Sandbox",
    "Saved. Applied at the next session start.":
        "Gespeichert. Gilt ab dem nächsten Session-Start.",
    "Shared prefix: the saves are the desktop's, no sync.":
        "Geteiltes Präfix: Die Spielstände gehören dem Desktop, kein Abgleich.",
    "Taken over from the desktop": "Vom Desktop übernommen",
    "The host is busy with another check. Try again when it ends.":
        "Auf dem Host läuft gerade eine andere Prüfung. Danach erneut versuchen.",
    "This game's prefix": "Präfix dieses Spiels",
    "This picture is larger than {size}.": "Dieses Bild ist größer als {size}.",
    "This file is no PNG or JPEG picture.": "Diese Datei ist kein PNG- oder JPEG-Bild.",
    "Uploaded, stored with Save": "Hochgeladen, wird mit Speichern übernommen",
    "This sandbox now writes game updates to the host library (library_rw).":
        "Diese Sandbox schreibt Spiel-Updates jetzt in die Host-Bibliothek "
        "(library_rw).",
    "Up": "Nach oben",
    "Upload …": "Hochladen …",
    "Yes": "Ja",
    "none": "keins",
    "{n} game(s) added.": "{n} Spiel(e) hinzugefügt.",
    "{n} game(s) copied to {sandbox}.": "{n} Spiel(e) nach {sandbox} kopiert.",
    # Web Devices page
    "this device": "dieses Gerät",
    "Signed in {time}": "Angemeldet {time}",
    "Revoke '{name}'?": "»{name}« abmelden?",
    "'{name}' has to sign in again with a new code.":
        "»{name}« muss sich mit einem neuen Code erneut anmelden.",
    "This is the device you are using: this page signs out.":
        "Das ist dieses Gerät: diese Seite meldet sich ab.",
    "'{name}' revoked.": "»{name}« abgemeldet.",
    "Download client (Linux / Steam Deck)": "Client herunterladen (Linux / Steam Deck)",
    "Version {version}, {size}.": "Version {version}, {size}.",
    # Web Sandboxes page: Steam login on the host
    "Steam login (opens on the host's screen)":
        "Steam-Login (öffnet sich am Bildschirm des Hosts)",
    "Steam login on the host": "Steam-Login am Host",
    "Open Steam": "Steam öffnen",
    "Close desktop Steam and open": "Desktop-Steam schließen und öffnen",
    "Steam open on the host …": "Steam am Host offen …",
    "Steam closed, but no login was found.":
        "Steam wurde geschlossen, aber kein Login gefunden.",
    "The web service has no display to open Steam on. Use the streamed login.":
        "Der Webdienst hat keinen Bildschirm, auf dem Steam sich öffnen kann. "
        "Den gestreamten Login verwenden.",
    "This sandbox's Steam is open on the host. Close it first.":
        "Das Sandbox-Steam ist am Host offen. Zuerst schließen.",
    "Setup: {n} problem(s)": "Setup: {n} Problem(e)",
    "Moonlight client '{name}' waits for pairing.":
        "Moonlight-Client '{name}' wartet aufs Pairing.",
    "Device '{name}' asks for access.":
        "Gerät '{name}' bittet um Zugriff.",
    "Web service: stopped": "Web-Service: gestoppt",

    # -- tray ------------------------------------------------------------
    "Open podstage": "podstage öffnen",
    "Stop {name}": "{name} stoppen",
    "Enter pairing PIN …": "Pairing-PIN eingeben …",
    "Open web UI": "Web-UI öffnen",
    "Add device …": "Gerät hinzufügen …",
    "Quit, keep streaming": "Beenden, Stream läuft weiter",
    "Stop the session and quit": "Session stoppen und beenden",
    "podstage keeps running in the tray.": "podstage läuft im Tray weiter.",
    "The session of '{name}' ended.": "Die Session von '{name}' wurde beendet.",
    "The session of '{name}' is running.": "Die Session von '{name}' läuft.",
    "A streaming session is running.": "Eine Streaming-Session läuft.",
    "A session is starting or stopping.": "Eine Session startet oder stoppt gerade.",
    "There is no sandbox '{name}'.": "Es gibt keine Sandbox '{name}'.",

    # -- access requests -------------------------------------------------
    "Request access": "Zugriff anfragen",
    "Waiting for approval on the host …": "Warte auf Freigabe am Host …",
    "Compare on the host: {check}": "Am Host vergleichen: {check}",
    "Access denied on the host.": "Zugriff am Host abgelehnt.",
    "config.toml holds {value}; Save keeps it until you change the field.":
        "In config.toml steht {value}; Speichern behält es, bis du das Feld änderst.",
    "Devices sign in through the web service. Turn it on in Setup.":
        "Geräte melden sich über den Webdienst an. Unter »Setup« einschalten.",
    "Access requests are switched off: devices sign in with a code.":
        "Zugriffsanfragen sind ausgeschaltet: Geräte melden sich mit einem Code an.",
    "Open Setup": "Setup öffnen",
    "The device was revoked elsewhere.": "Das Gerät wurde anderswo abgemeldet.",
    "No code? Ask the host for access with the device name above.":
        "Kein Code? Mit dem Gerätenamen oben am Host Zugriff anfragen.",
    "The request expired. Ask again.": "Die Anfrage ist abgelaufen. Erneut anfragen.",
    "The host dropped the request. Ask again.":
        "Der Host hat die Anfrage verworfen. Erneut anfragen.",
    "The host takes no access requests. Sign in with a code.":
        "Der Host nimmt keine Zugriffsanfragen an. Mit einem Code anmelden.",
    "Wait a few minutes, then ask again.": "Ein paar Minuten warten, dann erneut anfragen.",
    "Another device is waiting for an answer. Try again in a few minutes.":
        "Ein anderes Gerät wartet auf eine Antwort. In ein paar Minuten erneut versuchen.",
    "Access request": "Zugriffsanfrage",
    "'{name}' at {address} asks for access. Allowed, it controls podstage like any "
    "signed-in device.":
        "»{name}« unter {address} bittet um Zugriff. Freigegeben steuert es podstage wie "
        "jedes angemeldete Gerät.",
    "Allow only if the device shows {check}.": "Nur freigeben, wenn das Gerät {check} zeigt.",
    "Allow": "Freigeben",
    "Deny": "Ablehnen",
    "The request expired or was answered elsewhere.":
        "Die Anfrage ist abgelaufen oder wurde anderswo beantwortet.",
    "Allow access requests": "Zugriffsanfragen erlauben",
    "Lets a device ask for access without a code; you allow or deny each request.":
        "Ein Gerät kann ohne Code um Zugriff bitten; jede Anfrage gibst du frei oder lehnst sie ab.",
    "Answer …": "Beantworten …",
    "Or download the client from {url} and request access there.":
        "Oder den Client von {url} laden und dort Zugriff anfragen.",
    "Allow device '{name}' ({address})?": "Gerät »{name}« ({address}) freigeben?",
    "Allow device '{name}' …": "Gerät »{name}« freigeben …",
    "'{name}' allowed.": "»{name}« freigegeben.",
    "'{name}' denied.": "»{name}« abgelehnt.",
    "Access requests are switched off. The request was denied.":
        "Zugriffsanfragen sind ausgeschaltet. Die Anfrage wurde abgelehnt.",
    "mDNS service, NVIDIA CDI spec.": "mDNS-Dienst, NVIDIA-CDI-Spec.",
    "Opens the sandbox Steam on the desktop.":
        "Öffnet das Sandbox-Steam auf dem Desktop.",
    "Windows and Wine defaults (Microsoft, Temp, wine…), caches (dxvk, "
    "NVIDIA, D3DSCache, shader caches) and empty folders.":
        "Windows- und Wine-Standards (Microsoft, Temp, wine…), Caches "
        "(dxvk, NVIDIA, D3DSCache, Shader-Caches) und leere Ordner.",
    "'{name}' is set up. Start the session on the 'Session' page.":
        "'{name}' ist eingerichtet. Die Session lässt sich auf der Seite "
        "»Session« starten.",
    "(the desktop's, used in place)": "(das des Desktops, an Ort und Stelle)",
    "Also remove shared pieces (mDNS service, NVIDIA CDI spec)":
        "Auch geteilte Bestandteile entfernen (mDNS-Dienst, "
        "NVIDIA-CDI-Spec)",
    "DualSense pad (gyro)": "DualSense-Pad (Gyro)",
    "Filled from the desktop shortcut. Save keeps it and switches this "
    "sandbox to library_rw.":
        "Aus der Desktop-Verknüpfung ausgefüllt. Speichern übernimmt es "
        "und stellt diese Sandbox auf library_rw um.",
    "Filled from the desktop shortcut. Save keeps it.":
        "Aus der Desktop-Verknüpfung ausgefüllt. Speichern übernimmt es.",
    "Gamepad reconnect": "Gamepad-Reconnect",
    "Not copied: {names}. An overlay sandbox cannot share an official "
    "Proton prefix; switch {sandbox} to library_rw first.":
        "Nicht kopiert: {names}. Eine Overlay-Sandbox kann kein Präfix "
        "eines offiziellen Proton teilen; {sandbox} zuerst auf library_rw "
        "umstellen.",
    "Not taken over: an overlay sandbox cannot share an official "
    "Proton prefix.":
        "Nicht übernommen: Eine Overlay-Sandbox kann kein Präfix eines "
        "offiziellen Proton teilen.",
    "On, but not running. The web checks above say why.":
        "An, läuft aber nicht. Die Web-Prüfungen oben nennen den Grund.",
    "Pending: save folder {n} waits for its Wine prefix on the host "
    "(no drive_c yet)":
        "Wartet: Spielstandordner {n} braucht sein Wine-Präfix auf dem "
        "Host (noch kein drive_c)",
    "Restore the snapshot of {when} into {side}? The current state "
    "there goes into a snapshot first.":
        "Snapshot von {when} in {side} wiederherstellen? Der aktuelle "
        "Stand dort kommt vorher in einen Snapshot.",
    "Start anyway leaves the taken-over games out of this session.":
        "Trotzdem starten lässt die übernommenen Spiele in dieser Session "
        "weg.",
    "sunshine only.": "Nur sunshine.",
    "sunshine only. For PlayStation controllers.":
        "Nur sunshine. Für PlayStation-Controller.",
}

"""German (de) translation catalog. Keys are the English source strings.

Only entries that actually differ from the English source are listed; where a
term is identical in both languages (Session, Setup, Start, Stop, Client, Port,
Login, Pause, Backend …) the English fallback already yields correct German.
Referenced page/button names use »…« guillemets, matching the code style.
"""


TEXTS: dict[str, str] = {
    # -- app shell / global state ----------------------------------------
    "○ stopped": "○ gestoppt",
    "● running": "● läuft",
    "Sandboxes": "Sandboxen",
    "Quit podstage?": "podstage beenden?",
    "A streaming session is running{owner}. Quitting stops the container and "
    "ends the stream.\n\nStop it and quit?":
        "Eine Streaming-Session läuft{owner}. Beim Beenden wird der Container "
        "gestoppt und der Stream beendet.\n\nStoppen und beenden?",

    # -- logs page -------------------------------------------------------
    "Clear": "Leeren",
    "Resume": "Weiter",

    # -- session page ----------------------------------------------------
    "Pair …": "Pairen …",
    "Pair a new moonlight client by PIN (session must be running)":
        "Neuen moonlight-Client per PIN pairen (Session muss laufen)",
    "Game": "Spiel",
    "Preview": "Vorschau",
    "Refresh every": "Aktualisieren alle",
    "How often the preview is captured, 0 turns it off. From the next "
    "stream start.":
        "Wie oft die Vorschau aufgenommen wird, 0 schaltet sie aus. Ab dem "
        "nächsten Stream-Start.",
    "{w}x{h}@{r} | follows the connected client":
        "{w}x{h}@{r} | folgt dem verbundenen Client",
    "Preview appears here while streaming.":
        "Die Vorschau erscheint hier während des Streams.",
    "Preview is off": "Vorschau ist aus",
    "waiting for preview …": "warte auf Vorschau …",
    "no new frames": "keine neuen Frames",
    "Stream quality": "Stream-Qualität",
    "NVENC preset": "NVENC-Preset",
    "Apply live": "Live übernehmen",
    "Apply immediately to the running session (stream briefly reconnects)":
        "Auf die laufende Session sofort anwenden (Stream verbindet kurz neu)",
    "Bitrate & codec come from the moonlight client. These are the "
    "server-side quality.":
        "Bitrate & Codec kommen vom moonlight-Client. Dies ist die "
        "serverseitige Qualität.",
    "Bitrate & codec come from the moonlight client. {backend} applies "
    "this at the next session start.":
        "Bitrate & Codec kommen vom moonlight-Client. {backend} übernimmt "
        "dies ab dem nächsten Session-Start.",
    "Error correction": "Fehlerkorrektur",
    "Keep without client": "Ohne Client halten",
    " min": " min",
    "How long the session survives without a client (sleep, WiFi drop). "
    "After that moonshine ends it, the running game with it.":
        "Wie lange die Session ohne Client weiterläuft (Standby, WLAN-Abbruch). "
        "Danach beendet moonshine sie, das laufende Spiel mit.",
    "moonshine default ({pct} %)": "moonshine-Standard ({pct} %)",
    "Redundancy against packet loss. Higher survives a lossy WiFi and "
    "costs bandwidth. 0 turns it off.":
        "Redundanz gegen Paketverlust. Höher übersteht ein verlustbehaftetes "
        "WLAN und kostet Bandbreite. 0 schaltet sie ab.",
    "Saved. Applies at the next session start.":
        "Gespeichert. Gilt ab dem nächsten Session-Start.",
    "The {backend} backend has no live quality settings. These apply to "
    "sunshine profiles only.":
        "Das Backend {backend} hat keine Qualitätseinstellungen zur Laufzeit. "
        "Diese gelten nur für sunshine-Profile.",
    "VBV buffer increase (%): larger reduces artifacts in fast motion. "
    "0 = sunshine default.":
        "VBV-Puffer-Erhöhung (%): größer reduziert Artefakte bei schnellen "
        "Bewegungen. 0 = sunshine-Standard.",
    "Open sunshine web UI": "sunshine Web-UI öffnen",
    "Saved. Applies from the next stream start. Use 'Apply live' for a "
    "running session.":
        "Gespeichert. Gilt ab dem nächsten Stream-Start. »Live übernehmen« "
        "wendet es auf eine laufende Session an.",
    "starting …": "startet …",
    "stopping …": "stoppt …",
    "Error": "Fehler",
    "Big Picture / menu": "Big Picture / Menü",
    "{n} session(s)": "{n} Session(s)",
    "'{name}' is not set up. Start the Steam login on the 'Sandboxes' page.":
        "'{name}' ist nicht eingerichtet. Steam-Login auf der Seite "
        "»Sandboxen« starten.",
    "Starting container (provisioning + podman) …":
        "Container wird gestartet (Provisionierung + podman) …",
    "'{name}' picks its resolution at startup.\nResolution for this session:":
        "'{name}' wählt seine Auflösung beim Start.\nAuflösung für diese "
        "Session:",
    "PIN submitted but no pairing completed. Restart the "
    "pairing in moonlight.":
        "PIN übermittelt, aber kein Pairing abgeschlossen. Pairing in "
        "moonlight neu starten.",
    "Client '{name}' paired. moonlight can stream now.":
        "Client '{name}' gepairt. moonlight kann jetzt streamen.",
    "Paired. moonlight can stream now.":
        "Gepairt. moonlight kann jetzt streamen.",
    "Pairing failed: {msg}": "Pairing fehlgeschlagen: {msg}",
    "Applying live … (stream briefly interrupts)":
        "Wende live an … (Stream unterbricht kurz)",
    "Applied live. The stream is reconnecting.":
        "Live angewendet. Der Stream verbindet sich neu.",
    "No running session. The setting is saved and applies from the next start.":
        "Keine laufende Session. Die Einstellung ist gespeichert und gilt ab "
        "dem nächsten Start.",
    "Saved. Live apply failed: {msg}":
        "Gespeichert. Live-Anwendung fehlgeschlagen: {msg}",
    "Server name": "Servername",
    "Name moonlight lists and the server announces. Leave it empty to derive "
    "one from the sandbox and backend. Applies at the next session start.":
        "Name, den moonlight auflistet und den der Server ankündigt. Leer "
        "lassen, um ihn aus Sandbox und Backend abzuleiten. Gilt ab dem "
        "nächsten Session-Start.",
    "auto (client decides)": "automatisch (Client entscheidet)",
    "generic HID": "generisches HID",
    "Virtual pad sunshine creates. 'auto' follows what the client reports; "
    "pin one if a client gets the wrong pad.":
        "Virtuelles Pad, das sunshine erstellt. 'auto' folgt dem, was der "
        "Client meldet; einen Typ festlegen, wenn ein Client das falsche Pad "
        "bekommt.",
    "Saved. The pad applies from the next stream start: the device bind is "
    "fixed when the container starts.":
        "Gespeichert. Das Pad gilt ab dem nächsten Stream-Start: die "
        "Geräteanbindung steht beim Start des Containers fest.",

    # -- pair dialog -----------------------------------------------------
    "Pair client": "Client pairen",
    "PIN from moonlight, e.g. 1234": "PIN aus moonlight, z. B. 1234",
    "Device name": "Gerätename",
    "Select '{server}' in moonlight and enter the 4-digit PIN it shows here.":
        "In moonlight »{server}« auswählen und die angezeigte 4-stellige "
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
    "Discards this sandbox's writes onto the shared game libraries. Host "
    "libraries and the sandbox HOME are untouched.":
        "Verwirft die Schreibzugriffe dieser Sandbox auf die geteilten "
        "Spiele-Bibliotheken. Host-Bibliotheken und Sandbox-HOME bleiben "
        "unberührt.",
    "Clear overlay?": "Overlay leeren?",
    "Discard '{name}'s writes onto the shared game libraries ({size})? Game "
    "updates applied in a session are lost and re-apply next time. The host "
    "libraries and the sandbox HOME are untouched.":
        "Die Schreibzugriffe von '{name}' auf die geteilten "
        "Spiele-Bibliotheken verwerfen ({size})? In einer Session angewendete "
        "Spiel-Updates gehen verloren und werden beim nächsten Mal neu "
        "angewendet. Host-Bibliotheken und Sandbox-HOME bleiben unberührt.",
    "Overlay of '{name}' cleared.": "Overlay von '{name}' geleert.",
    "Pick at startup": "Beim Start wählen",
    "✓ logged in": "✓ eingeloggt",
    "empty": "leer",
    "✗ no login": "✗ kein Login",
    "'Streamed login' signs in over the stream, 'Start Steam login' opens "
    "the isolated Steam on the desktop. Either way the game library "
    "is provisioned afterwards.":
        "»Gestreamter Login« meldet über den Stream an, »Steam-Login "
        "starten« öffnet das isolierte Steam auf dem Desktop. In beiden "
        "Fällen wird die Spiele-Bibliothek danach provisioniert.",
    "Streamed login": "Gestreamter Login",
    "Extra mounts": "Zusätzliche Mounts",
    "Invalid extra mount": "Ungültiger Mount",
    "One host directory per line, mounted at the same path in the "
    "session. Read-only overlay by default. Append ':rw' for "
    "launchers that update themselves in place.":
        "Ein Host-Verzeichnis pro Zeile, wird unter demselben Pfad in die "
        "Session gemountet. Standard ist ein read-only-Overlay. ':rw' "
        "anhängen für Launcher, die sich selbst aktualisieren.",
    "Boots this sandbox into Big Picture's Steam sign-in over the "
    "stream. No window opens on the host.":
        "Startet diese Sandbox in Steams Big-Picture-Anmeldung über den "
        "Stream. Auf dem Host öffnet sich kein Fenster.",
    "The sandbox\n{home}\nboots into Big Picture's Steam sign-in over "
    "the stream: connect with moonlight and log in with the QR code "
    "(Steam Mobile App) or the on-screen keyboard.\n\nContinue?":
        "Die Sandbox\n{home}\nstartet in Steams Big-Picture-Anmeldung über "
        "den Stream: mit moonlight verbinden und per QR-Code (Steam-Mobile-"
        "App) oder Bildschirmtastatur einloggen.\n\nFortfahren?",
    "Starting login session …": "Starte Login-Session …",
    "Login session failed: {msg}": "Login-Session fehlgeschlagen: {msg}",
    "Login session running: connect with moonlight and sign in. "
    "Stop the session on the Session page when you are done. The "
    "next regular start provisions the game library.":
        "Login-Session läuft: mit moonlight verbinden und einloggen. "
        "Danach die Session auf der Session-Seite stoppen. Der nächste "
        "normale Start provisioniert die Spiele-Bibliothek.",

    # -- sandbox page: profile dialog -----------------------------------
    "Edit profile": "Profil bearbeiten",
    "New profile": "Neues Profil",
    "custom": "benutzerdefiniert",
    "e.g. deck, laptop, livingroom": "z. B. deck, laptop, wohnzimmer",
    "WidthxHeight@Hz, e.g. 1920x1080@60": "BreitexHöhe@Hz, z. B. 1920x1080@60",
    "moonlight port": "moonlight-Port",
    "Backend": "Backend",
    "sunshine works on every supported GPU. moonshine encodes with Vulkan "
    "Video, which needs an NVIDIA RTX, AMD RDNA2+ or Intel Arc GPU. "
    "The Setup page checks this machine.":
        "sunshine läuft auf jeder unterstützten GPU. moonshine kodiert per "
        "Vulkan Video, was eine NVIDIA RTX, AMD RDNA2+ oder Intel Arc "
        "voraussetzt. Die Setup-Seite prüft diese Maschine.",
    "Needs Vulkan video encode (NVIDIA RTX, AMD RDNA2+, Intel Arc). Save "
    "the profile, then build its image on the Setup page.":
        "Braucht Vulkan-Video-Encode (NVIDIA RTX, AMD RDNA2+, Intel Arc). "
        "Profil speichern, dann auf der Setup-Seite das Image bauen.",
    "Keyboard": "Tastatur",
    "variant, e.g. nodeadkeys": "Variante, z. B. nodeadkeys",
    "XKB layout of the streamed session. Empty keeps moonshine's default "
    "(us).":
        "XKB-Belegung der gestreamten Session. Leer behält moonshines "
        "Standard (us).",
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
    "Invalid name": "Ungültiger Name",
    "Only letters, digits, '-' and '_' are allowed "
    "(must start with a letter or digit).":
        "Nur Buchstaben, Ziffern, '-' und '_' erlaubt "
        "(muss mit Buchstabe oder Ziffer beginnen).",
    "Name taken": "Name vergeben",
    "A profile '{name}' already exists.": "Ein Profil '{name}' existiert bereits.",
    "Invalid resolution": "Ungültige Auflösung",
    "Format: WidthxHeight@Hz, e.g. 1920x1080@60":
        "Format: BreitexHöhe@Hz, z. B. 1920x1080@60",
    "Port in use": "Port belegt",
    "Port {port} is already used by profile '{name}'.":
        "Port {port} nutzt bereits das Profil '{name}'.",

    # -- sandbox page: delete dialog ------------------------------------
    "Delete '{name}'": "'{name}' löschen",
    "Remove only the profile (keep sandbox data)":
        "Nur das Profil entfernen (Sandbox-Daten behalten)",
    "Delete profile AND sandbox data: {home} ({size})":
        "Profil UND Sandbox-Daten löschen: {home} ({size})",
    "Type '{name}' to confirm": "Zum Bestätigen '{name}' eintippen",
    "The sandbox holds a logged-in Steam account, settings and save games for "
    "this client.":
        "Die Sandbox enthält einen eingeloggten Steam-Account, Einstellungen "
        "und Spielstände dieses Clients.",

    # -- sandbox page: status messages ----------------------------------
    "Profile '{name}' created. Now use 'Start Steam login' to set it up.":
        "Profil '{name}' angelegt. Jetzt »Steam-Login starten« für die "
        "Einrichtung.",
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
    "Stop the running streaming session first. Steam can only run once.":
        "Erst die laufende Streaming-Session stoppen. Steam kann nur einmal "
        "laufen.",
    "Steam login": "Steam-Login",
    "Steam will now start visibly with the isolated sandbox\n{home}\nAny "
    "running desktop Steam will be closed.\n\nLog in there (confirm Steam "
    "Guard), then close Steam.\nContinue?":
        "Steam wird jetzt sichtbar mit der isolierten Sandbox\n{home}\n"
        "gestartet. Ein evtl. laufendes Desktop-Steam wird geschlossen.\n\n"
        "Dort einloggen (Steam Guard bestätigen), dann Steam schließen.\n"
        "Fortfahren?",
    "Steam will now start visibly with the isolated sandbox\n{home}\n\nLog in "
    "there (confirm Steam Guard), then close Steam.\nContinue?":
        "Steam wird jetzt sichtbar mit der isolierten Sandbox\n{home}\n\n"
        "gestartet. Dort einloggen (Steam Guard bestätigen), dann Steam "
        "schließen.\nFortfahren?",
    "Closing desktop Steam …": "Schließe Desktop-Steam …",
    "Preparing sandbox …": "Bereite Sandbox vor …",
    "Preparation failed: {msg}": "Vorbereitung fehlgeschlagen: {msg}",
    "Steam is running isolated for '{name}'. Log in, then close Steam "
    "(Steam → Exit).":
        "Steam läuft isoliert für '{name}'. Einloggen und danach Steam "
        "schließen (Steam → Beenden).",
    "Steam could not be started. Is it installed?":
        "Steam konnte nicht gestartet werden. Ist es installiert?",
    "Profile vanished. Nothing was provisioned.":
        "Profil verschwunden. Nichts provisioniert.",
    "Steam exited but no login was found. Try 'Start Steam login' again.":
        "Steam wurde beendet, aber kein Login gefunden. »Steam-Login starten« "
        "erneut versuchen.",
    "Login detected, provisioning the game library …":
        "Login erkannt, provisioniere Spiele-Bibliothek …",
    "'{name}' is set up. Start the session on the 'Session' page.":
        "'{name}' ist eingerichtet. Die Session lässt sich auf der Seite "
        "»Session« starten.",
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
    "Where the sandboxes are stored. Changing this moves the existing "
    "sandboxes.":
        "Wo die Sandboxes gespeichert werden. Eine Änderung verschiebt die "
        "bestehenden Sandboxes.",
    "Change …": "Ändern …",
    "Choose a folder for the sandbox homes":
        "Ordner für die Sandbox-Homes wählen",
    "Stop the running session before moving sandboxes.":
        "Stoppe die laufende Session, bevor du Sandboxes verschiebst.",
    "Sandbox location unchanged.": "Sandbox-Speicherort unverändert.",
    "Sandboxes moved to {path}.": "Sandboxes nach {path} verschoben.",
    "Desktop integration": "Desktop-Integration",
    "Start the server GUI at login (autostart)":
        "Server-GUI beim Login starten (Autostart)",
    "Show in the distribution's application menu":
        "Im Anwendungsmenü der Distribution anzeigen",
    "Streaming": "Streaming",
    "Close the desktop Steam when a session starts":
        "Desktop-Steam beim Start einer Session schließen",
    "Off: disable the desktop Steam's \"Guide Button "
    "Focuses Steam\", or Guide presses open its Big Picture.":
        "Aus: im Desktop-Steam \"Guide Button Focuses Steam\" "
        "deaktivieren, sonst öffnen Guide-Drücke dessen Big Picture.",
    "Language": "Sprache",
    "Automatic (system)": "Automatisch (System)",
    "Applies after restarting the GUI.": "Wirkt nach einem Neustart der GUI.",
    "This Python lacks {pkgs}, so podstage cannot save its settings. "
    "Install it for this interpreter:\n\n{cmd}":
        "Diesem Python fehlt {pkgs}, damit kann podstage keine Einstellungen "
        "speichern. Für diesen Interpreter installieren:\n\n{cmd}",
    "Language saved. Restart the GUI to apply.":
        "Sprache gespeichert. GUI neu starten, um sie zu übernehmen.",
    "pkexec is missing: no graphical privilege "
    "elevation. Run fixes via sudo (podstage setup).":
        "pkexec fehlt: keine grafische Rechtefreigabe. Fixes per sudo "
        "ausführen (podstage setup).",
    "Build image": "Image bauen",
    "Install (pkexec)": "Installieren (pkexec)",
    "Fix (pkexec)": "Beheben (pkexec)",
    "Fix": "Beheben",
    "Autostart enabled. The GUI starts at the next login.":
        "Autostart aktiviert. Die GUI startet beim nächsten Login.",
    "Autostart disabled.": "Autostart deaktiviert.",
    "Added to the application menu.": "Im Anwendungsmenü hinzugefügt.",
    "Removed from the application menu.": "Aus dem Anwendungsmenü entfernt.",
    "Application menu: {e}": "Anwendungsmenü: {e}",
    "{label} running …": "{label} läuft …",
    "Exit code {rc}": "Exit-Code {rc}",
    "Image built.": "Image gebaut.",
    "Building {image} | step {n}/{total} | {what}":
        "Baue {image} | Schritt {n}/{total} | {what}",
    "Clean up": "Aufräumen",
    "No superseded images.": "Keine überholten Images.",
    "Removed {n} superseded image(s), {gb} GB.":
        "{n} überholte(s) Image(s) entfernt, {gb} GB.",
    "Keep the last preview frame during static scenes":
        "Bei statischem Bild das letzte Vorschaubild behalten",
    "Off hides the preview 45 s after the last new frame.":
        "Aus blendet die Vorschau 45 s nach dem letzten neuen Frame aus.",
    "Experimental features": "Experimentelle Features",
    "Applied at the next session start. Container-side features need a "
    "current runtime image.":
        "Gilt ab dem nächsten Session-Start. Container-seitige Features "
        "brauchen ein aktuelles Runtime-Image.",
    "HDR stream": "HDR-Stream",
    "DualSense pad (gyro)": "DualSense-Pad (Gyro)",
    "sunshine only. For PlayStation controllers.":
        "Nur sunshine. Für PlayStation-Controller.",
    "Emulates a DualSense instead of the Xbox pad: gyro, matching glyphs. "
    "Needs /dev/uhid. Steam Deck: turn Steam Input off in moonlight.":
        "Emuliert ein DualSense statt des Xbox-Pads: Gyro, passende "
        "Tastensymbole. Braucht /dev/uhid. Steam Deck: Steam Input in "
        "moonlight ausschalten.",
    "Enables HDR in the compositor. Whether the stream carries it is "
    "unverified.":
        "Schaltet HDR im Compositor ein. Ob der Stream es trägt, ist "
        "unverifiziert.",
    "Performance metrics (FPS)": "Performance-Metriken (FPS)",
    "Shows the running game's FPS on the Session page. Needs a gamescope "
    "with the perf query (3.16+).":
        "Zeigt die FPS des laufenden Spiels auf der Session-Seite. Braucht "
        "ein gamescope mit Perf-Query (3.16+).",
    "Hold Select to press Guide": "Select halten drückt Guide",
    "Hold Select/Back to send Guide, which opens the Steam menu. For "
    "clients that cannot send it themselves. A Steam Deck's local "
    "Steam consumes the button.":
        "Select/Back halten sendet Guide, das öffnet das Steam-Menü. Für "
        "Clients, die es selbst nicht senden können. Am Steam Deck "
        "konsumiert das lokale Steam die Taste.",
    "Applies at the next session start.":
        "Gilt ab dem nächsten Session-Start.",
    "Reconnect gamepad": "Gamepad neu verbinden",
    "Write game updates to the host library":
        "Spiel-Updates in die Host-Library schreiben",
    "Mounts the shared Steam libraries read/write. Updates from the "
    "sandbox persist on the host.":
        "Bindet die geteilten Steam-Libraries read/write ein. Updates aus "
        "der Sandbox bleiben auf dem Host erhalten.",
    "Host library": "Host-Library",
    "Briefly disconnects and reconnects the streamed pads.":
        "Trennt die gestreamten Pads kurz und verbindet sie neu.",
    "Gamepads disconnected and reconnected.":
        "Gamepads getrennt und neu verbunden.",
    "reconnecting …": "verbinde neu …",
    "Gamepad reconnect": "Gamepad-Reconnect",
    "Lets the reconnect button fake an unplug/replug of the streamed pads. "
    "No effect on DualSense or moonshine pads.":
        "Lässt den Reconnect-Knopf ein Ab- und Anstecken der gestreamten "
        "Pads vortäuschen. Ohne Wirkung auf DualSense- und moonshine-Pads.",
    "Mouse && keyboard input": "Maus- && Tastatur-Eingabe",
    "Streams the client's mouse and keyboard into the session.":
        "Leitet Maus und Tastatur des Clients in die Session.",
    "Recommended off for controller-only clients. Applies at the next "
    "session start.":
        "Für reine Controller-Clients empfohlen: aus. Gilt ab dem nächsten "
        "Session-Start.",
    "sunshine only.": "Nur sunshine.",
    "Experimental features apply from the next session start.":
        "Experimentelle Features gelten ab dem nächsten Session-Start.",
    "Checks the GitHub releases for a newer version.":
        "Prüft die GitHub-Releases auf eine neuere Version.",
    "Installed: {current}": "Installiert: {current}",
    "Check for updates": "Auf Updates prüfen",
    "Open release page": "Release-Seite öffnen",
    "podstage {current} is up to date.": "podstage {current} ist aktuell.",
    "Version {latest} is available (installed: {current}).":
        "Version {latest} ist verfügbar (installiert: {current}).",
    "The release notes mention an image rebuild.":
        "Die Release-Notes erwähnen einen Image-Rebuild.",
    "Update check failed: {msg}": "Update-Prüfung fehlgeschlagen: {msg}",
    "udev rules installed. Input isolation and device access "
    "are set up.":
        "udev-Regeln installiert. Eingabe-Isolation und Gerätezugriff "
        "sind eingerichtet.",
    "Done.": "Erledigt.",

    # -- setup page: uninstall --------------------------------------------
    "Remove podstage": "podstage entfernen",
    "Removes the udev rules, firewall ports, runtime "
    "image, data and configuration.":
        "Entfernt die udev-Regeln, Firewall-Ports, das Runtime-Image, "
        "Daten und Konfiguration.",
    "Also delete sandboxes (Steam logins, saves)":
        "Auch Sandboxen löschen (Steam-Logins, Spielstände)",
    "Also remove shared pieces (mDNS service, NVIDIA CDI spec)":
        "Auch geteilte Bestandteile entfernen (mDNS-Dienst, NVIDIA-CDI-Spec)",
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

    # -- login guards ------------------------------------------------------
    "Open sandbox Steam": "Sandbox-Steam öffnen",
    "Close sandbox Steam?": "Sandbox-Steam schließen?",
    "The sandbox Steam is open on the desktop. Close it and "
    "start the stream?":
        "Das Sandbox-Steam ist auf dem Desktop geöffnet. Schließen und den "
        "Stream starten?",
    "Could not close the sandbox Steam. Close it manually.":
        "Sandbox-Steam konnte nicht geschlossen werden. Bitte manuell schließen.",
    "'{name}' has no Steam login yet. Log in via "
    "the 'Sandboxes' page first.":
        "»{name}« hat noch keinen Steam-Login. Zuerst über die Seite "
        "»Sandboxen« anmelden.",
    "Follow the client's resolution":
        "Auflösung folgt dem Client",
    "Render at the connecting client's resolution. The one above is only "
    "the fallback. sunshine locks the first client's mode until the "
    "session restarts, moonshine follows every reconnect.":
        "Rendert in der Auflösung des verbindenden Clients. Die oben ist nur "
        "der Fallback. sunshine fixiert den Modus des ersten Clients bis zum "
        "Session-Neustart, moonshine folgt jedem Reconnect.",
    "Stop the session to switch the backend.":
        "Zum Wechseln des Backends die Session stoppen.",
    "Applies at the next session start. Each backend keeps "
    "its own pairings.":
        "Gilt ab dem nächsten Session-Start. Jedes Backend führt eigene "
        "Pairings.",
    "Client (auto)":
        "Client (auto)",
    "Add folder …": "Ordner hinzufügen …",
    "writable": "schreibbar",
    "Add the chosen folder as ':rw', which lets the session change host "
    "files.":
        "Fügt den gewählten Ordner als »:rw« hinzu, die Session darf dann "
        "Host-Dateien verändern.",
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
    "podstage writes them into the sandbox's Steam: shortcut, pictures, compat "
    "tool and folders. Nothing to set up in Big Picture.":
        "podstage trägt sie im Steam der Sandbox ein: Verknüpfung, Bilder, "
        "Compat-Tool und Ordner. In Big Picture ist nichts einzurichten.",
    "This sandbox has no Steam login yet. Games stay saved and show up in Big "
    "Picture after the first login.":
        "Diese Sandbox hat noch keinen Steam-Login. Die Spiele bleiben "
        "gespeichert und erscheinen nach dem ersten Login in Big Picture.",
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
    "Folders in the session": "Ordner in der Sitzung",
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
    "This folder comes from the start file, working folder or prefix and is "
    "always mounted.":
        "Dieser Ordner kommt aus Startdatei, Arbeitsordner oder Präfix und "
        "wird immer eingehängt.",
    "Folders the game reads stay read-only: its writes land in the sandbox. "
    "Write access writes through to the host, needed for a prefix shared with "
    "the desktop. For saves, use Saves below.":
        "Ordner, die das Spiel liest, bleiben schreibgeschützt: Schreibzugriffe "
        "landen in der Sandbox. Mit Schreibzugriff geht es durch auf den Host, "
        "nötig für ein Präfix, das der Desktop mitbenutzt. Für Spielstände "
        "gibt es unten »Spielstände«.",
    "Environment": "Umgebung",
    "Variable": "Variable",
    "Value": "Wert",
    "Add variable": "Variable hinzufügen",
    "Remove variable": "Variable entfernen",
    "${HOST_HOME} is your home on the desktop, ${SANDBOX_HOME} the sandbox's "
    "home in the session ($HOME there).":
        "${HOST_HOME} ist dein Home auf dem Desktop, ${SANDBOX_HOME} das Home "
        "der Sandbox in der Sitzung (dort $HOME).",
    "Desktop and session": "Desktop und Sitzung",
    "Warn if this runs on the desktop": "Warnen, wenn das auf dem Desktop läuft",
    "process pattern (regex), e.g. [g]ame[.]exe":
        "Prozessmuster (Regex), z. B. [g]ame[.]exe",
    "Start with the session": "Mit der Sitzung starten",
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
    "Remove '{name}' from this sandbox? Its shortcut and pictures disappear "
    "from Big Picture at the next session start; the game's files stay.":
        "»{name}« aus dieser Sandbox entfernen? Verknüpfung und Bilder "
        "verschwinden beim nächsten Sitzungsstart aus Big Picture, die "
        "Spieldateien bleiben.",
    "Unsaved changes": "Ungespeicherte Änderungen",
    "Discard the changes to this game?": "Änderungen an diesem Spiel verwerfen?",
    "Not saved": "Nicht gespeichert",
    "A game needs a name and a start file.":
        "Ein Spiel braucht einen Namen und eine Startdatei.",
    "New shortcut id": "Neue Verknüpfungs-ID",
    "With this change Steam sees a new game: play time and the Steam Input "
    "layout start over, the Proton prefix with the saves moves along. "
    "Save anyway?":
        "Mit dieser Änderung sieht Steam ein neues Spiel: Spielzeit und "
        "Steam-Input-Belegung beginnen von vorn, das Proton-Präfix mit den "
        "Spielständen zieht mit um. Trotzdem speichern?",
    "'{other}' starts with the session now. Start '{name}' instead?":
        "»{other}« startet bisher mit der Sitzung. Stattdessen »{name}« starten?",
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
    "<b>{name}</b> runs on the desktop. Its prefix or saves are shared with "
    "the sandbox; running it twice can damage them.":
        "<b>{name}</b> läuft auf dem Desktop. Präfix oder Spielstände teilt es "
        "mit der Sandbox, ein zweiter Start kann sie beschädigen.",
    "Process {pid}, pattern <code>{pattern}</code>":
        "Prozess {pid}, Muster <code>{pattern}</code>",
    "If started anyway, its saves are not synced during that session.":
        "Startest du trotzdem, werden seine Spielstände in dieser Sitzung "
        "nicht abgeglichen.",
    "Start anyway": "Trotzdem starten",
    "Check again": "Erneut prüfen",

    # -- games page: save sync -------------------------------------------
    "Saves": "Spielstände",
    "Saves differ": "Konflikt",
    "Saves differ: host {host} | {sandbox} {time}":
        "Spielstände weichen ab: Host {host} | {sandbox} {time}",
    "Both sides changed since the last sync. Nothing was overwritten; the "
    "sandbox plays its own copy until you choose.":
        "Beide Seiten haben sich seit dem letzten Abgleich geändert. Nichts "
        "wurde überschrieben, die Sandbox spielt bis zu deiner Wahl mit ihrer "
        "eigenen Kopie.",
    "Keep host": "Host behalten",
    "Keep {sandbox}": "{sandbox} behalten",
    "The other state stays as a snapshot.": "Der andere Stand bleibt als Snapshot erhalten.",
    "Keeping {side} at the next session start.":
        "{side} wird beim nächsten Sitzungsstart behalten.",
    "A marked cover: its saves differ between the host and the sandbox. "
    "Open the game to choose.":
        "Markiertes Cover: Die Spielstände auf Host und Sandbox weichen ab. "
        "Zum Entscheiden das Spiel öffnen.",
    "host": "Host",
    "never": "nie",
    "● Conflict": "● Konflikt",
    "Synced {time}": "Abgeglichen {time}",
    "Not synced yet": "Noch nicht abgeglichen",
    "Save folder on the host": "Spielstandordner auf dem Host",
    "folder on the host, e.g. ~/.local/share/SomeGame":
        "Ordner auf dem Host, z. B. ~/.local/share/SomeGame",
    "Save folder in the session": "Spielstandordner in der Sitzung",
    "path in the session, derived from the host folder":
        "Pfad in der Sitzung, abgeleitet vom Host-Ordner",
    "Remove folder pair": "Ordnerpaar entfernen",
    "Find save folder …": "Speicherordner suchen …",
    "Add folder pair": "Paar hinzufügen",
    "Sync now": "Jetzt abgleichen",
    "Push the saves of games that ended and apply a pending choice "
    "(running session)":
        "Spielstände beendeter Spiele übertragen und eine vorgemerkte Wahl "
        "anwenden (laufende Sitzung)",
    "Linux games: choose the folder with Browse …":
        "Linux-Spiele: Ordner mit »Durchsuchen …« wählen",
    "Lists the user folders of a Wine prefix, newest first":
        "Listet die Benutzerordner eines Wine-Präfix, neueste zuerst",
    "Fix the save folders first": "Erst die Spielstandordner korrigieren",
    "Synced at every game start and end; the host holds the truth. Before "
    "anything is overwritten, the old state goes into a snapshot. Changed "
    "folders apply at the next session start.":
        "Abgleich bei jedem Spielstart und -ende, der Host ist maßgeblich. "
        "Bevor etwas überschrieben wird, kommt der alte Stand in einen "
        "Snapshot. Geänderte Ordner gelten ab dem nächsten Sitzungsstart.",
    "Running in the session since {time}": "Läuft in der Sitzung seit {time}",
    "The sync after the game ended failed: {error}":
        "Der Abgleich nach Spielende ist fehlgeschlagen: {error}",
    "Pending: keep {side} at the next session start":
        "Vorgemerkt: {side} behalten beim nächsten Sitzungsstart",
    "Save folder {n}: {path} is created at the next session start":
        "Spielstandordner {n}: {path} wird beim nächsten Sitzungsstart angelegt",
    "Pending: save folder {n} waits for its Wine prefix on the host "
    "(no drive_c yet)":
        "Wartet: Spielstandordner {n} braucht sein Wine-Präfix auf dem Host "
        "(noch kein drive_c)",
    "Save folder {n}: {path} {reason}": "Spielstandordner {n}: {path} {reason}",
    "Working …": "Läuft …",
    "Save sync": "Spielstand-Abgleich",
    "The last {n} are kept, and both sides of an open conflict.":
        "Die letzten {n} bleiben erhalten, dazu beide Seiten eines offenen "
        "Konflikts.",
    "{side}, kept for the open conflict": "{side}, aufbewahrt für den offenen Konflikt",
    "{side}, at a conflict": "{side}, bei einem Konflikt",
    "{side}, before it was overwritten": "{side}, vor dem Überschreiben",
    "{side}, before a restore": "{side}, vor einer Wiederherstellung",
    "Restore": "Wiederherstellen",
    "Restore snapshot": "Snapshot wiederherstellen",
    "Restore the snapshot of {when} into {side}? The current state there "
    "goes into a snapshot first.":
        "Snapshot von {when} in {side} wiederherstellen? Der aktuelle Stand "
        "dort kommt vorher in einen Snapshot.",
    "Find save folder: {name}": "Speicherordner suchen: {name}",
    "A Wine prefix usually belongs to one game, so its user folders show "
    "where it saves. Newest changes first.":
        "Ein Wine-Präfix gehört meist zu einem Spiel, seine Benutzerordner "
        "zeigen also, wo es speichert. Neueste Änderungen zuerst.",
    "Prefix to scan": "Zu durchsuchendes Präfix",
    "Other prefix …": "Anderes Präfix …",
    "Host | {path} (the entry's prefix)": "Host | {path} (Präfix des Eintrags)",
    "Folder in the prefix": "Ordner im Präfix",
    "Files": "Dateien",
    "Changed": "Geändert",
    "Hidden: Windows and Wine defaults (Microsoft, Temp, wine…), caches "
    "(dxvk, NVIDIA, D3DSCache, shader caches) and empty folders.":
        "Ausgeblendet: Windows- und Wine-Standardordner (Microsoft, Temp, "
        "wine…), Caches (dxvk, NVIDIA, D3DSCache, Shader-Caches) und leere "
        "Ordner.",
    "This game has no Wine prefix yet: the sandbox creates it at the first "
    "start. Pick a prefix on the host with Other prefix …, or set the "
    "folders by hand with Browse … in the editor.":
        "Dieses Spiel hat noch kein Wine-Präfix, die Sandbox legt es beim "
        "ersten Start an. Ein Präfix auf dem Host mit »Anderes Präfix …« "
        "wählen oder die Ordner im Editor mit »Durchsuchen …« von Hand setzen.",
    "{path} is no Wine prefix: it has no drive_c/users.":
        "{path} ist kein Wine-Präfix: drive_c/users fehlt.",
    "No folder with files in this prefix's user folders.":
        "Kein Ordner mit Dateien in den Benutzerordnern dieses Präfix.",
    "{path} (kept)": "{path} (bleibt)",
    "not set: choose it with Browse … in the editor":
        "nicht gesetzt: im Editor mit »Durchsuchen …« wählen",
    "Use this folder": "Diesen Ordner verwenden",
    # takeover from the desktop
    "Take over from the desktop": "Vom Desktop übernehmen",
    "Take over from the desktop …": "Vom Desktop übernehmen …",
    "Take over": "Übernehmen",
    "Non-Steam shortcuts of the desktop's Steam that start a Windows game. "
    "The sandbox uses the game folder and the Wine prefix in place.":
        "Nicht-Steam-Verknüpfungen des Desktop-Steam, die ein Windows-Spiel "
        "starten. Die Sandbox nutzt Spielordner und Wine-Präfix an Ort und "
        "Stelle.",
    "State": "Status",
    "(none set)": "(keins gesetzt)",
    "ready": "bereit",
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
    "(the desktop's, used in place)": "(das des Desktops, an Ort und Stelle)",
    "Detach": "Lösen",
    "Detach the shared prefix": "Geteiltes Präfix lösen",
    "The sandbox then starts an empty prefix of its own.":
        "Die Sandbox startet dann ein leeres eigenes Präfix.",
    "This game uses an official Proton. Switch this sandbox to library_rw?":
        "Dieses Spiel nutzt ein offizielles Proton. Diese Sandbox auf "
        "library_rw umstellen?",
    "Not taken over: an overlay sandbox cannot share an official Proton "
    "prefix.":
        "Nicht übernommen: Eine Overlay-Sandbox kann kein Präfix eines "
        "offiziellen Proton teilen.",
    "Filled from the desktop shortcut. Save keeps it.":
        "Aus der Desktop-Verknüpfung ausgefüllt. Speichern übernimmt es.",
    "Filled from the desktop shortcut. Save keeps it and switches this "
    "sandbox to library_rw.":
        "Aus der Desktop-Verknüpfung ausgefüllt. Speichern übernimmt es und "
        "stellt diese Sandbox auf library_rw um.",
    "Wine writes here: always mounted for writing":
        "Wine schreibt hier: immer mit Schreibzugriff eingebunden",
    "Not copied: {names}. An overlay sandbox cannot share an official Proton "
    "prefix; switch {sandbox} to library_rw first.":
        "Nicht kopiert: {names}. Eine Overlay-Sandbox kann kein Präfix eines "
        "offiziellen Proton teilen; {sandbox} zuerst auf library_rw umstellen.",
    "Own copies in this sandbox": "Eigene Kopien in dieser Sandbox",
    "Add file …": "Datei hinzufügen …",
    "The session sees these files instead of the desktop's. Changes apply "
    "at the next session start.":
        "Die Sitzung sieht diese Dateien statt der des Desktops. Änderungen "
        "gelten ab dem nächsten Sitzungsstart.",
    "Remove own copy": "Eigene Kopie entfernen",
    "gone on the desktop": "auf dem Desktop nicht mehr vorhanden",
    "not applied, a link or a folder on the desktop":
        "nicht angewendet, auf dem Desktop ein Link oder Ordner",
    "changed {date}": "geändert {date}",
    "Its folder is not shared live in the session":
        "Ihr Ordner ist in der Sitzung nicht live geteilt",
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
    "Never run it on both sides at once. podstage checks at session start.":
        "Nie auf beiden Seiten gleichzeitig starten. podstage prüft das beim "
        "Sitzungsstart.",
    # desktop Steam and desktop games around a session
    "Process {pid} uses the shared prefix <code>{prefix}</code>":
        "Prozess {pid} nutzt das geteilte Präfix <code>{prefix}</code>",
    "Started anyway, this game is left out of the session.":
        "Startest du trotzdem, fehlt dieses Spiel in der Session.",
    "Desktop Steam is running": "Desktop-Steam läuft",
    "Desktop Steam is running with the same account. Taken-over games fail "
    "on both sides while both run.":
        "Desktop-Steam läuft mit demselben Konto. Übernommene Spiele scheitern "
        "auf beiden Seiten, solange beide laufen.",
    "Start anyway leaves the taken-over games out of this session.":
        "Trotzdem starten lässt die übernommenen Spiele in dieser Session weg.",
    "Close desktop Steam and start": "Desktop-Steam schließen und starten",
    "Could not close desktop Steam. Close it manually.":
        "Desktop-Steam konnte nicht geschlossen werden. Bitte manuell schließen.",
    "Desktop Steam is running with the same account. Desktop game starts fail "
    "until it is restarted after the session.":
        "Desktop-Steam läuft mit demselben Konto. Spielstarts auf dem Desktop "
        "scheitern, bis es nach der Session neu gestartet wurde.",
    "{name} runs on the desktop and is available in this session. Quit one "
    "side now.":
        "{name} läuft auf dem Desktop und ist in dieser Session verfügbar. "
        "Beende jetzt eine Seite.",
}

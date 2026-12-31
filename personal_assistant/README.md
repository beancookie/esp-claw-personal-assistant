# Personal Assistant

[English](README.md) | [简体中文](README.zh-CN.md)

Standalone ESP-Claw DATA-area App with seven pages: **Chat** (the default
home page), **Weather**, **Todo**, **Capsule**, **Music**, **Coding** (Dev) and
**GIF**.
It opens itself when a new reply arrives. Weather, todo and capsule state lives
only on the device in `<DATA>/data/personal_assistant/assistant.json`; the
Music page reads `<DATA>/music/*.mp3` (on the device `/sdcard/music`) directly
and never modifies `assistant.json`; the GIF page plays the single Hub-converted
JPEG frame package under `<DATA>/gif` (on the device `/sdcard/gif`) and also
never modifies `assistant.json`; the Coding page shows a read-only,
in-memory OpenCode development overview from the LAN Hub and also never writes
`assistant.json` or result files; weather configuration, todos and capsules
are managed through conversation by the device Agent (`assistant_mcp` Skill),
and a todo's checkbox or a capsule card can also be tapped directly on its
page; weather refresh asks the LAN service at the stateless same-host proxy
`POST /v1/assistant/weather` derived from `tts_url`, and the Coding page polls
`GET /v1/coding/status` on the same Hub origin for the lifetime of the App
(all monitored project summaries plus full detail for the default or selected
project). The top bar of Chat shows a one-line preview of the
user question that produced the reply; tapping it shows the full question.
Installing it does not change or rebuild the firmware; it lives in the
device's writable App root and only adds three router rules.

## Behavior

- Pages and startup: `start_page` accepts `chat`, `weather`, `todo`,
  `capsule`, `music`, `coding` or `gif` and defaults to `chat`; legacy values `home` and `schedule` map to
  `chat`, and an
  invalid value is ignored and falls back to `chat`. A pending `chat_focus`
  marker (left by a new reply) opens the page directly on Chat even when
  `start_page` is another page; ordinary historical replies at boot do not
  force the page away from the configured start page.
- Page menu: swipe down starting in the top edge zone
  (`max(24px, 16% of screen height)`) to open the page menu. The menu has no
  "Pages" title: it shows a short drag handle and a fixed-height plain-text
  title "Choose", followed by a fixed-height paging slot (paging dots or a
  `1/2` counter when there are multiple pages; the slot stays reserved on a
  single page so the card grid never shifts vertically), over a rounded light
  panel with a 3x2 card grid (three per row, at most two rows and up to 6
  entries per page; one to three entries occupy a single centered row). The
  current entry uses the orange accent with a pale orange outer ring, while
  other entries are white rounded cards with a thin border and larger centered
  labels; the footer shows "Tap to choose" (or "Tap · Swipe" with left/right
  chevrons when multiple pages exist), and the menu opens on the page
  containing the current page. Tap a card to switch to it, or tap anywhere outside the cards to close
  the menu. The menu has 7 entries and automatically spans two pages: page 1
  keeps the fixed 3x2 grid (Chat, Weather, Todo, Capsule, Music, Coding) and
  page 2 shows only the centered "GIF" card in its single row; swipe left/right
  to turn menu pages, while vertical swipes do nothing while the menu is open.
  On Chat this top-edge down swipe takes priority over history browsing; all
  other Chat gestures are unchanged.
- Weather, Todo, Capsule, Music and Coding pages:
  - Weather shows location, current temperature/condition, apparent
    temperature, humidity, wind, high/low and up to three forecast days, using
    the local cache/config in `assistant.json`.
  - Todo and Capsule lists share the same text size: each Todo item has a
    checkbox (empty accent outline when open, checked and dimmed when done)
    followed by the title (ellipsized to fit), with any due date on a smaller
    muted line below the title. The header keeps the open/done counts and adds
    `Todo 1/N` when there are multiple pages. Items are paginated dynamically to the usable
    body height so nothing is clipped; no overflow hint is shown, and all
    local todo items (up to 100) can be browsed. Tapping a checkbox touch area
    toggles that item between open and done, saves immediately and updates the
    counts and sort order while keeping the current Todo page; taps elsewhere
    on Todo do nothing. External todo changes detected by polling
    (revision/`updated_at` changes), leaving and re-entering Todo, or switching
    to Chat on a new reply reset Todo to page 1; otherwise the page is clamped
    to the valid page count.
  - Capsule is a low-structure capture inbox in the Weather/Todo/Capsule/Music swipe
    cycle, also reachable from the page menu. Each
    card shows up to two wrapped text lines plus an open/processed status and
    creation time; open cards use an accent bar and processed cards are muted
    with a green bar. The header keeps the open/processed counts and updates the
    updated-time line; multiple pages show `Capsule 1/N`. Capturing and editing
    text stays in Agent conversation (no on-device keyboard or recording).
    Tapping a capsule card toggles that item between open and processed, saves
    immediately through the shared section-update path and keeps the current
    Capsule page; taps outside cards do nothing. Vertical swipes turn item
    pages. External capsule changes detected by polling (revision/`updated_at`
    changes) and leaving/re-entering the page reset Capsule to page 1;
    otherwise the page is clamped. Save failures show a brief footer notice
    (`Save failed`, `Capsule removed` or `Update failed`). The empty state asks
    to capture capsules by chat.
  - Music reads regular `.mp3` files under `<DATA>/music` (case-insensitive
    extension; hidden/temp files and subdirectories are ignored), sorted
    case-insensitively by filename. The track title is the filename without
    `.mp3`; ID3 tags are not parsed. It has two views: the default list view
    paginates tracks (current track highlighted; tap a track to play it, tap
    the current track to toggle play/pause) and tapping the top current-track
    bar or the current track row enters the player view. The player view shows
    a large title, playback state, progress bar, elapsed/total time and
    previous/play-pause/next controls; tapping its top bar returns to the list.
    When a track finishes, the next track plays automatically and the list
    loops. Music keeps playing while switching to Weather/Todo/Capsule/Chat.
    When a new reply/TTS becomes active, music saves its position, pauses,
    closes the player and releases the amplifier; after TTS becomes idle it
    resumes from the saved position, but a manual pause is never auto-resumed.
    Closing the App or page stops playback and releases audio resources and the
    amplifier. The list refreshes when files change externally; removing the
    current track stops play and moves to the next track or the empty state.
  - Coding shows the read-only OpenCode development overview collected by the
    Hub: session status, work mode (`plan`/`build` or a custom agent) and title,
    project name/branch and changed-file stats
    (additions/deletions), current or recent tool with its file/URL target,
    pending permission summary, latest assistant progress snippet or the newer
    user input while it supersedes old progress (up to three wrapped lines,
    without a text prefix; progress uses green and input uses blue), and
    connection/update age/stale state. The default view is the selected
    project's detail layout; tapping the top project name or title opens the
    monitored project list (up to 16 projects), which pages vertically and
    shows each project's name, connection/session state and one-line progress
    or input summary without a text prefix (progress green, input blue). Tapping
    a project manually selects it and returns to its detail view. While the
    assistant App is running, Coding keeps polling `GET /v1/coding/status`
    derived from `tts_url` (or `tts_resolve_url`) through a short-lived child
    worker about every 2.5 seconds, with 2–15 second exponential backoff on
    failure; the first request omits the project filter and subsequent requests
    use `?project=<selected id>` for full detail. The child returns only a
    bounded raw JSON string and the parent parses and bounds it into memory,
    retaining at most 16 project summaries and the selected project's full
    detail. Nothing is written to `assistant.json`, result files or other
    storage, and no URL, directory, command or credential is persisted. Leaving
    the Coding page does not stop background refreshes; only closing the page
    or App cancels in-flight requests and stops polling. Disabled monitoring,
    missing `tts_url`, connection errors, stale/offline snapshots and empty
    snapshots are shown as short states, and the page keeps showing the latest
    snapshot with its age on the next successful poll. A long press on Coding
    reads the current bounded in-memory snapshot aloud through the existing TTS
    controller: in the detail view it reads the selected project's full
    information (connection or error state, project and branch, session
    status/title/work mode/model, pending permissions, full progress summary or
    newer user input, current tool, change totals and files, recent tools, and
    monitor version/age); in the list view it reads the list title, page number
    and the currently visible projects' overview. It interrupts current speech
    and restarts from the latest content on another long press, and sends no
    snapshot text to logs or storage; the saved reply spoken marker is
    preserved. The first successful snapshot only establishes a progress
    baseline for all projects. On later successful polls only each project's
    `session.progress` is compared: when any project gains new non-empty
    progress, regardless of the current page, open menu or active screensaver,
    the App automatically switches to Coding, closes the menu, exits the
    screensaver, returns to that project's detail view (matching the Chat
    auto-switch behavior for new replies; if a new Chat reply and a Coding
    progress update arrive in the same round, Chat takes priority), and plays
    one of the bundled pre-rendered voice prompts
    `assets/coding_update_1.wav` through `assets/coding_update_6.wav` once,
    randomly chosen without immediately repeating the previous prompt, through
    a dedicated `audio.player`. If multiple projects update in the same round,
    only one prompt plays and the project with the newest
    `session.updated_at_ms` is selected while the others are marked seen to
    avoid repeated prompts. Unchanged or cleared progress, input-only changes,
    other field changes, online/offline/time/page-age changes never prompt or
    switch. While TTS or music is actively playing the prompt is skipped
    without interrupting playback, though the automatic switch still happens.
    When done the player closes and cuts the amplifier reference immediately
    (the prompts end in digital silence) so idle codec noise is not amplified
    after playback; system volume and mute are never changed, and manual list
    selection never prompts while later new progress from any other project
    still auto-switches. No runtime TTS request is made for these prompts.
  - GIF is a normal in-app page reachable from the 7-item page menu but not
    part of the left/right swipe cycle. It validates and plays the single active
    package under `<DATA>/gif` (`active` marker, `manifest.json`, JPEG frames),
    loading only the current frame and releasing it right after drawing, and
    shows `No GIF` or `Invalid GIF` when the package is missing or corrupt.
    When a valid GIF exists, a separate idle timer (`gif_idle_delay_ms`,
    default 60 s, independent of `idle_screensaver`) temporarily overlays the
    GIF page without calling the normal page switch: the previous page, open
    menu, Chat question view, music and TTS playback keep their state. The
    first touch after auto-entry only exits the overlay and returns to that
    state (the whole gesture is consumed); new replies and Coding progress
    still preempt it, and opening the GIF page manually suppresses automatic
    returning. While a valid GIF exists the clock screensaver never activates;
    without a GIF the original clock screensaver is unchanged. The Hub
    converts GIFs to JPEG frames (about 8 fps, max edge 360 px, JPEG quality
    82) and the device only decodes JPEG frames.
  - Weather, Todo, Capsule, Music and Coding cycle in the order Weather -> Todo
    -> Capsule -> Music -> Coding -> Weather with left/right swipes. Taps on
    blank areas do not switch pages. The five footers show `1/5`, `2/5`, `3/5`,
    `4/5` and `5/5` (or a brief notice when present). Chat and GIF are reached
    through the top-edge menu (Chat also opens automatically on a new reply).
    Disabled, unavailable, stale, offline cache and error states are shown with
    a short error label (for example `Not configured`, `Timeout`, `Too large`,
    `Cache error`).
- Local assistant state and weather refresh: `<DATA>/data/personal_assistant/assistant.json`
  is the single source of truth for weather settings/cache, todos and capsules,
  written atomically without BOM with field/length/count limits (64 KiB, up to
  100 todos, titles up to 120 characters, due text up to 32, up to 30 capsules
  with text up to 160 characters). `core/common.lua`
  holds shared file/JSON/text helpers, `assistant/store.lua` owns the shared
  file envelope, atomic writes, legacy migration, raw-byte change detection and
  the unchanged compatibility API, while `assistant/weather_data.lua`,
  `assistant/todo_data.lua` and `assistant/capsule_data.lua` own their own
  validation, normalization and operations. Section writes re-read the latest
  file and update only `weather`, `todo` or `capsule`, so a background weather
  merge cannot overwrite a todo or capsule edit; direct checkbox/card toggles
  reuse the same section-update path and preserve the other sections. Timestamp fields (`updated_at`, `created_at_ms`, `generated_at`) remain
  plain JSON numbers in milliseconds; the device runtime has 32-bit integers
  and single-precision floats, so timestamps are scaled from decimal text
  instead of integer multiplication (which would overflow) and kept as exact
  decimal values for display and refresh-age calculations. Changes made by the
  Agent Skill are detected by comparing the raw local file bytes and refresh the
  page automatically. On first run, a legacy
  `<DATA>/data/personal_assistant/assistant_snapshot.json` is migrated only when
  `assistant.json` is missing or empty. `assistant/weather_refresh.lua` derives
  `POST /v1/assistant/weather` from `tts_url` (or `tts_resolve_url` when
  needed): a speech/resolve URL ending in `/v1/audio/speech` or
  `/v1/audio/resolve` has that path replaced with `/v1/assistant/weather`;
  any other http(s) TTS URL falls back to its `scheme://host[:port]` origin
  plus `/v1/assistant/weather`. The device therefore only talks to the same
  host as its configured TTS URL and stores no third-party API key. A
  short-lived child job (`assistant/weather_worker.lua`) performs the HTTP POST
  with the local weather request JSON, a 10-second request timeout, 64 KiB
  response cap, JSON/schema validation and an atomic result write that the
  weather module merges into `assistant.json`; the page polls the job
  non-blockingly, throttles job checks to about 100 ms, and schedules refresh
  by `assistant_refresh_ms` when explicitly configured, otherwise by
  `weather.refresh_minutes` from `assistant.json` (5..360 minutes, default 15).
  Failures retry with exponential backoff from 15 seconds up to 300 seconds
  (15/30/60/120/240/300 s), keep the previous local weather cache, and record
  the error in `assistant.json` for display. The last valid local state is
  always usable offline. If `tts_url` is empty the state is `unconfigured`;
  missing `thread`/`http` capabilities leave local data usable and report a
  worker error without blocking rendering or playback.
- Chat focus on new replies: `relay.lua` and `notify.push` publish the reply,
  clear the matching chat's thinking marker, and then write the root marker
  `<DATA>/data/personal_assistant/chat_focus`. A running
  page detects the marker or new reply on its 400 ms poll and switches to Chat,
  closes the menu, exits the screensaver, returns to the newest chat page 1,
  closes the question view and triggers TTS as usual. If the App is not running
  and no other foreground App owns the screen, `notify.push` starts it; the
  page consumes the marker at startup and opens on Chat. If another foreground
  App owns the screen, only the marker is retained (no app is interrupted); the
  next time this page runs it opens on Chat and shows the new reply.
- Reply history: the latest 1 reply is kept by default, configurable with
  `history_limit` (1..50). Every completed Agent text reply becomes the newest
  reply, and the page jumps back to the newest reply on page 1; older replies
  and their question, label and time sidecars are pruned to the configured
  count.
- The router rule `personal_assistant_question` matches incoming IM text messages
  before `im_any_message_agent` and stores the trimmed question per channel and
  chat. IM session wrappers (`<message ...>...</message>`) are unwrapped and XML
  entities decoded, so the stored question is the actual user text. It does not
  consume the event, so the Agent still receives the message. It also writes a
  per-chat thinking marker that expires after 120 seconds if no reply arrives.
- The router rule `personal_assistant_relay` matches the Agent `out_message` event
  with `content_type = text`, so permission prompts and error notices do not
  replace the displayed reply. It pairs the reply with the pending question from
  the same channel and chat, commits the reply before clearing that chat's
  thinking marker (so the thinking view cannot briefly reveal the old reply),
  and runs before the default IM delivery rules without consuming the event, so
  the IM message itself is sent normally.
- Auto-open: after storing a reply the notifier checks `app.list()`. It starts
  this App only when no other foreground App is running. If another foreground
  App owns the screen, the reply and `chat_focus` marker wait and appear the
  next time this page opens; the other App is never interrupted.
- Boot auto-start: the router rule `personal_assistant_startup` matches the firmware
  boot-completed event (`source = app`, `event_type = startup`,
  `event_key = boot_completed`) and runs `scripts/autostart.lua`, which starts
  this App with `replace = true` so the page enters the foreground after every
  boot instead of leaving the Launcher home screen on display.
- The page polls for a newer stored reply every 400 ms, so a running page
  updates in place.
- Display preprocessing: the page runs `chat/markdown.lua` over reply text for
  compact display of emphasis, headings, lists, links, code blocks and tables
  while keeping chord-aware wrapping; raw reply text is still sent to TTS and
  used for replay.
- Appearance: a shared warm light palette with white cards and an orange accent
  is used across Chat, Weather, Todo, the page menu, thinking state and
  screensaver by `chat/theme.lua` (plain rounded rectangles, header rule,
  footer capsule, battery icon and chevrons). Page titles and status lines are
  enlarged for readability, and the pull-down page menu uses a 3x2 rounded
  card grid without a "Pages" title, with a drag handle, a fixed-height
  plain-text title "Choose", a fixed-height paging slot, white thin-bordered
  cards, an orange current card with a pale orange outer ring and a centered
  footer hint. Weather uses a hero card with an oversized temperature plus
  condition/high-low (automatically stacked on narrow or long-text cases), a
  three-column metric strip, and larger forecast rows that adapt to the
  remaining height; 160 px compact screens show a single enlarged
  temperature/condition row with key metrics and no forecast.
  Decorative panels and the footer capsule are clipped to the circular screen's
  chord-safe spans; screens under 200 px use a compact mode that hides
  decorative extras without shrinking core text. Drawing uses only `fillRect`,
  `strokeRect`, `line`, `fillText` and `measureText`.
- Metadata: two lines below the title (about 70% of the body font size) show
  history position (for example `2/5`) and source label on the first line, and
  TTS state, server reachability and Wi-Fi status on the second. The publish-time `time_<stamp>.txt` sidecar is
  still written for stored replies but reply time is no longer shown on Chat.
- Agent thinking state: an incoming IM question writes a per-chat thinking
  marker and the matching Agent reply clears it, so different chats do not
  cancel each other. Markers use the shared device uptime clock and expire after
  120 seconds; expired or malformed markers are removed during polling. While
  any valid marker exists and TTS is not playing, queued, waiting, synthesizing
  or retrying, the page temporarily enters a thinking view without deleting or
  modifying stored replies: the old reply body, question preview, history
  position, source label, page number and chevrons are hidden, while
  the title (`正在思考`/`THINKING`), status line (`思考中`/`Thinking` plus
  server and Wi-Fi state) and battery remain, and the body shows
  `Agent 正在思考…`/`Agent is thinking…`
  centered. This also replaces the empty-state hint when no reply exists.
  Active TTS states keep the previous playback view until they finish; a stale
  TTS error state does not block the thinking view and is shown as thinking
  while the marker is active (with TTS unavailable the status line shows
  `思考中` alongside `语音不可用`/`TTS n/a`). Taps, swipes, history changes,
  question toggles and long-press replay are ignored during the thinking view
  while still refreshing the idle-screensaver activity timer. A new reply
  clears the marker and displays and plays normally; if a reply is committed
  while the marker is still present, the thinking view stays up and playback
  starts once the marker clears; 120-second expiry restores
  the previously displayed reply, page and history; opening the page while a
  marker is active keeps the old reply hidden without auto-playing it. The idle
  screensaver keeps its layout and only shows the thinking state in its status
  line. The page checks markers every 400 ms. Receiving a question does not
  start the page on its own; a page that is already running updates on its next
  poll.
- Swipe vertically to browse retained history (swipe down for older, swipe up
  for newer); a vertical swipe starting in the bottom system exit-gesture zone
  (`max(24px, 12% of height)`) is ignored. Browsing history only changes the
  displayed reply and never starts playback; long-press replays the viewed
  reply. Horizontal paging, the header question toggle and long-press replay
  all act on the reply currently being viewed. A new reply returns to the
  newest reply, closes the question view and starts playback. While the
  thinking view is active all of these gestures are ignored while still
  resetting the idle-screensaver timer.
- Optional idle screensaver (off by default; `idle_screensaver = true`): after
  `idle_delay_ms` without touch the page switches to a clock/status screen
  showing time, date, Wi-Fi, server/TTS status and battery when available; the
  status card uses a larger responsive font and compresses line spacing on
  small panels; an unsynchronized clock shows `--:--` and a clock-not-synced
  hint. The clock
  refreshes every second. The screensaver only replaces the displayed page: it
  does not turn off the backlight or stop ongoing TTS playback. The first touch
  only wakes the page: the whole gesture (down, move, up, tap, swipe) is
  consumed without paging, opening the question or long-press replay, and a new
  down is needed for normal interaction. A new reply exits the screensaver
  automatically; config changes take effect after reopening the page or on the
  next reply.
- Pages are not auto-rotated; the old `page_interval_ms` setting is ignored.
  While the active reply is being spoken, the chat page follows the spoken
  character progress up to the `tts_max_chars` limit. The expanded question
  stays on its selected page; returning to the reply resumes at the current
  speech position. Turning a chat page by hand pauses following for that
  reply until the next reply arrives.
- Scheduled tasks or local scripts that send their own IM message can mirror it
  on the page by loading the shared notifier after a successful send:

  ```lua
  local storage = require("storage")
  package.path = storage.join_path(storage.get_root_dir(),
      "apps", "personal_assistant", "scripts", "?.lua") .. ";" .. package.path
  require("chat.notify").push(message, nil, "定时任务：热点速递")
  ```

  The second argument is the user question (or `nil`); the optional third
  argument is a source label shown in the top bar. `chat.notify.push` also marks
  Chat focus so a running page switches to Chat and a newly started page opens
  on Chat. A failing page update does not need to abort the script's own IM
  delivery.
- The top bar shows the question text itself, truncated to the measured header
  width with an ellipsis. Tap the top bar to open the full question in the
  content area; a long question is wrapped against the circular row widths and
  paged with the same page controls. Tap the top bar again to return to the
  reply. Replies without a question show their source label (for example a
  scheduled task name) and fall back to the default title `对话` (`CHAT`) when
  neither exists.
- Replies are capped at 24 KiB of UTF-8 and questions at 8 KiB; longer text is
  cut at a codepoint boundary. The full stored text remains readable through
  paging. A reply too large for the router's 64 KiB action payload is not shown.
- Circular panels use the visible-area chord width of each text row: lines
  near the top and bottom of the circle are shorter, middle lines use more of
  the screen, and circular-panel lines are centered horizontally. Rectangular
  and rounded panels keep left-aligned text inside their visible span.
- Voice playback: the latest Agent reply and scheduled-task pushes are spoken
  through the LAN TTS service (Mili TTS by default; Edge TTS is used only when
  explicitly selected, with no automatic fallback)
  while this page is the foreground App. The user question is never spoken.
  The page sends the raw reply text and optional source label to the service,
  which strips Markdown and URLs, matches a label profile and splits the text
  into short punctuation-aware segments. The device starts playing segment 0
  as soon as it arrives, queues one prefetched segment at a time for ordered
  playback on one reusable player, and still speaks the full reply. On PSRAM
  boards the active and prefetched MP3 segments are cached in `/ramfs`; when
  unavailable, the cache falls back to `<DATA>/data/personal_assistant/tts/`. Before a new
  reply starts, the device calls `POST /v1/audio/resolve` for the label policy
  and priority: high-priority replies may interrupt normal playback or a
  pending retry; normal replies wait behind an active high-priority reply and
  only the latest normal reply is queued; `queue`/`drop` policies are honored,
  and an unavailable resolve endpoint or older service falls back to normal
  priority. Segment requests retry transient network/HTTP 5xx failures up to
  three times with 1/2/4 s backoff; HTTP 4xx and hard failures abort the
  segment. After a final recoverable reply failure (network, timeout, 5xx,
  empty audio or lost worker), the same unspoken reply is retried after
  `tts_retry_cooldown_ms`; a new reply, manual long-press replay or closing the
  page cancels the pending retry. HTTP 4xx is never auto-retried. Failures and
  missing audio support are logged and leave the page usable; leaving the page
  stops playback, cancels the request job and removes cached audio without
  touching the device volume, and a never-played latest reply is spoken when
  the page next opens. See [Voice playback](#voice-playback).


## Font size

Body text defaults to `30px` on a `360x360` panel and scales with the shorter
screen side. Larger panels use larger text, smaller panels use smaller text.
The configured size is clamped to `16..48px` on a 360 panel and to the panel's
scalable maximum on smaller panels.

Override it without rebuilding the App:

- Prefer `<DATA>/data/personal_assistant/config.json`:

  ```json
  {"font_size": 34}
  ```

  On the device storage root this is `/fatfs/data/personal_assistant/config.json`.
- `launcher.json`'s `args` also accepts `font_size` (for example
  `"args": {"font_size": 34}`); `config.json` takes priority over `args`, and
  the automatic size is used when neither sets a valid number.

The configuration is read when the page opens and again whenever a new reply
arrives, so editing `config.json` takes effect on the next reply without
restarting the device. Header preview, footer, line height and page breaks are
recalculated for the chosen size.

## Controls

| Control | Action |
| --- | --- |
| Swipe down starting in the top edge zone (`max(24px, 16% of height)`) | Open the page menu on every page (3x2 rounded card grid with fixed title "Choose", up to 6 entries per page, one centered row for 1–3 entries); tap a card to switch page or tap outside to close |
| Page menu with multiple pages: swipe left/right | Next/previous menu page (with 6 or fewer entries there is one page and no paging) |
| On Weather/Todo/Capsule/Music/Coding, swipe left/right | Next/previous among Weather, Todo, Capsule, Music and Coding in the order Weather -> Todo -> Capsule -> Music -> Coding -> Weather (taps on blank areas do not switch pages) |
| Music: tap a track row | Play that track; tapping the current track toggles play/pause and enters the player view |
| Music: tap the top current-track bar (list view) | Enter the player view when there is a current track |
| Music: tap the top bar (player view) | Return to the music list view |
| Music: tap player controls | Previous / play or pause / next (list loop) |
| Music (list view): swipe up/down | Next/previous track list page (stops at the first/last page) |
| Todo: tap a checkbox touch area | Toggle that item between open and done (centered on the checkbox, at least 44 px wide and full row height, clamped to the card); keeps the current Todo page |
| Todo/Capsule: swipe up | Next item page |
| Todo/Capsule: swipe down | Previous item page (a down swipe starting in the top edge zone opens the page menu; a swipe starting in the bottom system gesture zone is ignored) |
| Capsule: tap a card touch area | Toggle that capsule between open and processed; keeps the current Capsule page |
| Capsule: tap elsewhere | No action |
| Chat: tap the top question bar | Show the full question; tap again to return to the reply |
| Chat: tap the left half or swipe right | Previous page |
| Chat: tap the right half or swipe left | Next page |
| Chat: swipe down | Older history reply (ignored when starting in the bottom system gesture zone; a down swipe in the top edge zone opens the menu instead) |
| Chat: swipe up | Newer history reply |
| Chat: long-press the screen for about 0.6 s | Replay the currently viewed reply's voice from the start; leaves paging and the question view unchanged |
| Coding: tap the top project name or title | Toggle between the project detail and project list views |
| Coding (list view): swipe up/down | Next/previous project list page (no wrap; stops at first/last page) |
| Coding (list view): tap a project | Manually switch to that project's detail view without prompting |
| Coding: long-press the screen for about 0.6 s | In the detail view read the selected project's full snapshot aloud; in the list view read the list title, page info and visible projects' overview; another long press restarts with the latest content |
| After automatic GIF idle entry: first touch | Exit the GIF overlay and return to the previous page/menu/question state; the whole gesture is consumed |
| Page menu: tap "GIF" | Open the GIF page (not in the left/right swipe cycle; a manually opened GIF page never seeks the idle overlay) |

Touch details:

- The top-edge menu gesture is checked before page gestures when the menu is
  closed, including on Chat. With the menu open, taps on cards switch pages,
  taps elsewhere close it, left/right swipes turn menu pages when there are
  multiple pages, and vertical swipes do not change pages or history.
  Non-chat pages other than Coding do not handle long press; the screensaver
  wake gesture rules apply first on all pages, including the automatic idle
  GIF overlay whose first touch only exits and restores the prior page, menu,
  question, music and TTS state.
- Tapping the top question bar toggles the full question only when the current
  reply has a question and the tap lands in the header area; otherwise the tap
  pages by screen half. While the question is open, left/right taps or swipes
  turn the question's own pages; tapping the top bar again returns to the
  reply. A vertical history swipe from the question view closes the question
  view and shows page 1 of the target reply.
- On Todo, tapping a checkbox touch area toggles that item between open and
  done without cycling pages. The touch area is centered on the checkbox, at
  least 44 px wide (clamped to the card) and spans the full row height; taps
  elsewhere on Weather/Todo do nothing. Saves re-read the latest
  `assistant.json` and update only that todo; success refreshes counts and sort
  order while keeping the current Todo page, and failure shows a brief footer
  notice (`Save failed`, `Todo removed` or `Update failed`).
- On Todo, vertical swipes turn item pages instead of cycling pages: swipe up
  for the next page and swipe down for the previous page, stopping at the first
  and last page. A down swipe starting in the top edge zone opens the page menu
  first, and vertical swipes starting in the bottom system gesture zone are
  ignored; left/right swipes still cycle Weather/Todo/Capsule/Music/Coding, while taps
  outside checkbox touch areas do nothing.
- On Capsule, tapping a card touch area toggles that item between open and
  processed without leaving the page; taps outside cards do nothing.
  Left/right swipes cycle Weather -> Todo -> Capsule -> Music -> Coding -> Weather.
  Vertical swipes turn capsule pages the same way as Todo (down
  swipe in the top edge zone opens the menu; bottom system zone is ignored).
  Saves reuse the latest `assistant.json` section update path and keep the
  current Capsule page on success; failures show `Save failed`, `Capsule
  removed` or `Update failed` briefly in the footer.
- On Music, vertical swipes turn list pages in the list view and do nothing in
  the player view; left/right swipes cycle pages in both views. Tapping a
  track row plays it (or toggles play/pause and enters the player view when it
  is the current track); tapping the list header/current-track bar enters the
  player view, and tapping the player header returns to the list. Finishing a
  track advances automatically with a list loop, and removing the current file
  switches to the next track (continuing playback if it was playing) or the
  empty state. TTS activity
  pauses music, closes the player and releases the amplifier; once TTS is idle
  only previously playing music resumes from its saved position, while a
  manual pause stays paused. Closing the App stops playback and releases the
  player and amplifier.
- Coding defaults to the selected project's detail view. Tapping the top
  project name or title opens the project list; the list shows only the current
  page, turns pages with vertical swipes, and tapping a project card manually
  switches to that project and returns to detail. An automatic switch caused by
  new progress also returns to the detail view; if another page was visible,
  the menu was open or the screensaver was active, it first switches to Coding,
  closes the menu and exits the screensaver. Taps on blank areas do not
  change pages.
- Tap the left/right half or swipe right/left to turn pages. Turning reply
  pages by hand pauses TTS auto-follow for that reply until the next reply
  arrives. Long-press replay keeps the current page and question view
  unchanged.
- Long press requires holding for about 600 ms with movement within
  `max(12px, 8% of min(width, height))`; moving beyond that cancels the long
  press. Once long press fires, the release tap and any swipe in that gesture
  are ignored to avoid accidental paging. Holding for about 0.6 s replays the
  currently viewed reply's voice from the start; if it is already playing,
  playback restarts from segment 0. It also works while the question view is
  open, and does nothing for an empty reply or when voice playback is disabled.
  On Coding, the same long press speaks the current development snapshot
  instead (full selected-project info in detail view, list title/page and
  visible-project overview in list view), restarting from the latest content if
  pressed again; it does not change the stored reply spoken marker and leaves
  the screen and menu state unchanged.
- Vertical swipes starting in the bottom `max(24px, 12% of height)` zone do
  not change history, leaving that area to the system exit gesture; left/right
  paging and swipes are not restricted by that zone. Switching history loads
  page 1 of the target reply, closes the question view and does not start
  voice playback.
- While the screensaver is shown, the first touch `down` only wakes the page
  and the rest of that gesture (`move`, `up`, `tap`, `swipe`) is consumed: it
  cannot tap, page, change history or long-press. A new `down` restores normal
  interaction. TTS auto-follow is paused during the screensaver and resumes
  after wake; a new reply exits the screensaver and starts playback.

The footer shows `page / pages` for the active reply or question view. When the
board exposes a BQ27220 fuel gauge on I2C port 0 address `0x55`, the footer also
shows a battery icon and percentage, refreshed every 5 seconds; it turns red at
20% or below and disappears if the gauge cannot be read. While the gauge reports
charge current above +5 mA, the battery body shows a lightning bolt instead of
the fill level; it returns to the normal filled icon once charge current drops
to +2 mA or below (including at full charge). The system exit gesture (swipe up
from the bottom edge) also closes the App. The empty state explains how replies
appear.

## Battery indicator

Battery display is enabled by default. Override it in
`<DATA>/data/personal_assistant/config.json`:

```json
{"battery_show": true, "battery_interval_ms": 5000}
```

`launcher.json`'s `args` accepts the same keys. `battery_show` must be a
boolean; `battery_interval_ms` is clamped to `1000..600000` milliseconds.
`config.json` takes priority over `args`, and the settings are read when the
page opens and again whenever a new reply arrives.

## Voice playback

Voice playback uses the native Rust LAN TTS service in
[`service`](../service/README.md); the current service defaults to Mili TTS
for Mandarin with no automatic Edge fallback, and also accepts explicit `mili`
or `edge` requests.
For default segmented playback the page requests punctuation-aware segments
from `POST /v1/audio/speech` through a child Lua job, plays the first segment
as soon as it arrives, keeps at most one next segment prefetched, and queues
ready segments for ordered playback on one reusable `audio.player`; requests
and downloads never block rendering, paging or battery updates.

- Scope: completed Agent text replies and messages pushed through
  `notify.push`. Only the foreground page speaks; if another App owns the
  screen the reply waits silently and is spoken when the page next opens.
- Label profiles and priority: the page derives `POST /v1/audio/resolve`
  (`<base>/v1/audio/resolve`) from `tts_url`, or uses the explicit
  `tts_resolve_url`. High-priority replies interrupt normal playback or a
  pending retry. A normal reply during active high-priority playback is queued
  as the latest waiting normal reply; `queue` and `drop` policies returned by
  the server are honored. Resolve failures or an older service fall back to
  normal priority and interrupt behavior. Explicit device `voice`, `speed` and
  `max_chars` values are sent as overrides; when omitted they are not sent, so
  server defaults and label profiles apply.
- Text preparation: the service cleans Markdown/code/links, adds the optional
  label, applies the selected summary strategy, truncates to `max_chars` and
  splits the spoken text into segments. The device sends the raw reply text,
  label and segment index. Voice, speed, max-chars, summary strategy, priority
  and interrupt policy can be configured per label on the server.
- Segment queue and player reuse: the controller keeps one `audio.player` for
  the whole reply and feeds it segments from an ordered FIFO queue. It creates
  the player only when the first segment is ready, reuses it for every later
  segment, and closes it only when the reply finishes, fails or is interrupted
  by a newer reply or higher-priority reply. At most one prefetched segment is
  held behind active playback; malformed segment metadata aborts the reply.
- Retries: segment network/HTTP 5xx failures retry up to three times with
  1/2/4 s backoff; HTTP 4xx and hard failures abort. After a final recoverable
  whole-reply failure (network, timeout, 5xx, empty audio or lost worker), the
  controller keeps the same unspoken reply and retries it after
  `tts_retry_cooldown_ms` (default 15000 ms). A new reply, manual long-press
  replay, high-priority interruption or page close cancels the pending retry.
  HTTP 4xx is not auto-retried.
- Spoken marker and amplifier: `tts_spoken` is written only after the final
  segment finishes playing, so a failed reply can retry on cooldown or when
  the page next opens. On ESP-VoCat v1.0 boards the speaker PA enable is GPIO4;
  the TTS controller and Music page share the singleton `voice/amplifier.lua`
  module (a single instance through the Lua `require` cache with per-owner
  reference counting). Owners acquire the amplifier before driving audio and
  release it when done; the last release disables it after about 100 ms to
  avoid an audible pop, and App close releases it immediately. TTS log messages
  (`tts PA enabled on GPIO4`, etc.) are unchanged. The page never changes
  `audio.output_volume()` or `audio.output_mute()`; idle silence comes from
  disabling the PA, so system mute state remains accurate and playback
  respects it. Music and TTS are mutually exclusive: when TTS becomes active
  (waiting/synthesizing/playing/queued/retry) music pauses and releases the
  amplifier, and resumes as needed once TTS is idle.
- Status and page sync: the metadata line reflects `Controller:status()`
  states such as idle, waiting, synthesizing, playing, retry countdown and
  error, plus server online/offline and current priority, and also shows Wi-Fi
  state. An active agent thinking marker replaces idle and stale errors with
  `思考中`/`Thinking` and enters the temporary thinking view; active playback,
  synthesis, waiting, queued and retry states keep priority. While the current
  reply plays, pages follow the proportional spoken character position from
  `X-Spoken-Chars` and `X-TTS-Total-Chars` (falling back to audio position and
  segment index on an older service); the expanded question view is never
  auto-paged.

Configure it in `<DATA>/data/personal_assistant/config.json`; `launcher.json`'s `args`
accepts the same keys, and `config.json` takes priority over `args`:

```json
{
  "tts_enabled": true,
  "tts_url": "http://<service-lan-ip>:5000/v1/audio/speech",
  "tts_resolve_url": "",
  "tts_format": "wav",
  "tts_timeout_ms": 90000,
  "tts_segment": true,
  "tts_retry_cooldown_ms": 15000,
  "tts_api_key": ""
}
```

| Key | Default | Notes |
| --- | --- | --- |
| `tts_enabled` | `true` | Boolean; set `false` to silence the page |
| `tts_url` | empty | Required explicit OpenAI-compatible speech endpoint; speech is unavailable while empty. Normally written automatically after scanning and selecting the device in the admin console. Host must pass `search_http_allowlist` |
| `tts_resolve_url` | empty | Optional policy resolve endpoint; when empty it is derived from the effective speech URL as `<base>/v1/audio/resolve` |
| `tts_engine` | empty | Supported engines are `mili` and `edge`; empty, `auto` or `server` follows the server default (Mili by default). Legacy config parsing remains compatible, but the old `kokoro` value is no longer supported by the current service |
| `tts_voice` | empty | Voice name such as Mili `suqing`/`linxi`/`luchuan` or Edge `zh-CN-XiaoxiaoNeural`/`zh-CN-YunxiNeural`; empty uses the server default for the selected engine or label profile. Legacy `zh_CN-huayan-medium` maps to the server default voice |
| `tts_model` | `tts-1` | Request `model` field |
| `tts_format` | `wav` | Requested audio format, `wav` or `mp3`, for single-request/full audio and when `/ramfs` is unavailable. With PSRAM `/ramfs`, segmented playback always downloads MP3 segments there |
| `tts_speed` | unset | Optional speed override (`0.5..2.0`); omitted so server defaults and label profiles can apply |
| `tts_max_chars` | unset | Optional spoken body limit override (`20..2000`); omitted so server defaults and label profiles can apply |
| `tts_timeout_ms` | `90000` | Per-request synthesis budget and worker HTTP idle timeout, `1000..120000` ms |
| `tts_segment` | `true` | Boolean; request and prefetch segments for progressive playback. Set `false` for the single full-audio request path |
| `tts_retry_cooldown_ms` | `15000` | Whole-reply automatic retry cooldown after a recoverable final failure, `1000..600000` ms |
| `tts_api_key` | empty | Optional bearer token |

For example, set `"tts_voice": "zh-CN-YunxiNeural"` to override the default
voice. To let server label profiles control voice, speed or max chars, leave
`tts_voice`, `tts_speed` and `tts_max_chars` unset or empty. Set
`"tts_segment": false` if the service does not support the optional `segment`
field. The legacy `tts_volume` key is ignored: playback uses the device's
current system volume, controlled by the firmware and device-side volume
settings.

The page reads these settings when it opens, again whenever a new reply
arrives, and every 3 seconds while running to re-resolve the TTS route. When
`tts_url` or `tts_resolve_url` changes it logs the change to device logs and
replays the current reply, so an endpoint written by the admin console takes
effect without restarting the device or waiting for a new reply. An explicit
`tts_url` is required: the Personal Assistant no longer performs device-side discovery
and no deployment address is embedded in the scripts. While `tts_url` is
unset, speech stays unavailable without blocking the page, and legacy
`tts_discovery_*` keys and cached `<DATA>/data/personal_assistant/tts_endpoint.json` files
are ignored. `scripts/voice/tts_worker.lua` runs as a child job for resolve queries
and segment HTTP requests; the service owns text cleanup, summarization,
segmentation and synthesis. Segment audio is transient cache only: on PSRAM
boards at most two MP3 segment files (current and prefetched) live in `/ramfs`
and are cleared on reboot; without `/ramfs` they live in
`<DATA>/data/personal_assistant/tts/` and are cleaned on page open and after playback.

### Device logs

`scripts/diagnostics/device_log.lua` wraps the Lua global `print` while still forwarding to
the original console output, so personal-assistant and TTS log lines are also buffered
in a bounded queue (at most 200 lines / 24 KiB; oldest lines are dropped when
full). The page loop flushes the queue without blocking through the short-lived
child job `scripts/diagnostics/device_log_worker.lua`, which posts JSON batches of at most 40
lines / 8 KiB to `<tts_url base>/v1/device/logs` (derived from the configured
`tts_url`, so `http://<host>:5000/v1/audio/speech` becomes
`http://<host>:5000/v1/device/logs`). Uploads run at most every 5 seconds with a
9-second timeout and retry with 5–60 second exponential backoff on failure, so a
slow or offline server never blocks rendering or playback. No extra setting or
API key is sent, and the endpoint is on the same allowlisted TTS host. Only Lua
`print` logs from the page/TTS scripts are collected (not firmware system logs);
if `thread`/`http` are unavailable, logs remain local console output only.

### Display, history and screensaver configuration

The same `config.json` also accepts these page keys (`launcher.json` `args`
supports them too; `config.json` wins). Example:

```json
{"start_page": "chat", "assistant_refresh_ms": 60000}
```

| Key | Default | Notes |
| --- | --- | --- |
| `history_limit` | `1` | Number of newest reply groups to keep (`1..50`), including their question/label/time sidecars; a new reply jumps back to newest |
| `idle_screensaver` | `false` | Boolean; set `true` to show the idle clock, date, Wi-Fi, server/TTS status and battery screen |
| `idle_delay_ms` | `60000` | Idle time before the screensaver appears, `1000..3600000` ms |
| `gif_idle_delay_ms` | `60000` | Independent idle delay before a valid GIF is overlaid automatically, `1000..3600000` ms; independent of `idle_screensaver` |
| `start_page` | `chat` | Initial page: `chat`, `weather`, `todo`, `capsule`, `music`, `coding` or `gif` (case-insensitive, trimmed); legacy `home` and `schedule` map to `chat`; invalid values log a warning and fall back to `chat`. A pending `chat_focus` marker overrides this at startup |
| `assistant_refresh_ms` | unset | Optional weather refresh override, `10000..3600000` ms; shorter values are clamped up, longer values clamped down, invalid values ignored. When unset, `weather.refresh_minutes` from local `assistant.json` is used (`5..360` minutes, default 15) |

`history_limit` is reread every 400 ms; `idle_screensaver`, `idle_delay_ms`
and `gif_idle_delay_ms` are read when the page opens and whenever a new reply
arrives, so edits take effect on the next reply or after reopening the page,
and a changed delay restarts the idle timer. `start_page` and
`assistant_refresh_ms` are read when the page opens, so edits take effect after
reopening the App. The screensaver and GIF overlay only replace the displayed
content, without changing backlight, volume or background TTS/music playback;
the clock updates every second, and the first touch's entire gesture is
consumed by wake-up/exit.

## Requirements

- A display with touch input and at least 160x160 pixels. The layout adapts to
  rectangular, rounded and circular panels through the `display_shape`
  library.
- The `display` Lua module and the router. The IM integration must publish
  incoming text `message` events and the Agent `out_message` event (the same
  events its delivery rules consume).
- For voice playback: an `audio` module build with `player` (WAV playback is
  built in; MP3 additionally needs the `mp3` decoder), the `thread` and `http`
  Lua modules, the `gpio` module on ESP-VoCat v1.0 boards for PA enable, and
  `search_http_allowlist` allowing the configured (or admin-configured) LAN
  TTS/resolve host; no `net` discovery module is required. The page still
  works without these capabilities. Music playback needs `audio` (with
  `audio.player`), `storage` and MP3 decode support (`mp3`), and shares the
  same `gpio` module for the amplifier; if these are missing the Music page
  still lists tracks but reports playback failures/unavailability. The Coding
  progress voice prompt uses the same optional `audio.player` and amplifier path
  and silently skips when they or the bundled WAV file are unavailable.
- The GIF page reads JPEG frame files under `<DATA>/gif` and needs the firmware
  `storage` module (`stat`/file reads) plus the `image` module
  (`image.load_file`); without `image` the page still opens and shows an error
  state without affecting other pages. Raw GIFs are never uploaded to the
  device; the Hub converts them to JPEG frame sequences with a longest edge of
  at most 360 px.
- For assistant pages: `http`, `thread`, `json` and `storage` Lua modules plus
  an explicit `tts_url` on the LAN service host (the weather proxy and
  development status URLs are derived as described above); the LAN host must
  allow the Open-Meteo hosts used by the service when fetching weather. Without
  network/thread support the pages still render local data and error states and
  never block Chat or TTS. The Coding page only reads
  `<tts origin>/v1/coding/status` and needs the Hub development monitor to be
  enabled; the `coding_mcp` Skill uses the same read-only endpoint.
- `/system/fonts/NotoSansSC-Regular-sub.ttf` for Chinese text. Without it the
  page falls back to the built-in ASCII font and switches its labels to
  English.
- Device scripts must fit the firmware's Lua source budget (64 KiB by default).
  Code is grouped under `scripts/core/` (shared helpers, worker paths, gesture
  and screensaver input state, and page navigation),
  `scripts/chat/` (Chat controller, state, layout, rendering, notifications,
  theme, Markdown and battery), `scripts/assistant/` (weather/todo/capsule/music/coding
  data and pages), `scripts/voice/` (TTS controller, shared amplifier, Dev voice prompt and worker) and
  `scripts/diagnostics/` (device logs). Modules use dotted Lua requires such as
  `require("chat.store")`; entry scripts (`main.lua`, `relay.lua`,
  `question.lua`, `autostart.lua`) stay at the root of `scripts/`. All scripts
  must stay within the size limit when editing them. Feature pages live in
  `scripts/assistant/`, implement the metadata/lifecycle/draw module interface
  (`id`, `label`, `cycle`, `new(env)`, `start/configure/poll/close`,
  `on_enter/on_leave/on_snapshot`, `draw(renderer, state)`) and are registered
  in `scripts/assistant/pages.lua`; `core/navigation.lua` polls every
  registered page each round.

## Install and maintain

From the repository root, with the device reachable over Wi-Fi:

```bash
python deploy/http_deploy.py http://<device-ip>
python deploy/http_deploy.py http://<device-ip> --status
python deploy/http_deploy.py http://<device-ip> --stop
python deploy/http_deploy.py http://<device-ip> --start
```

- The default run stops a running page, uploads the package files to
  `/apps/personal_assistant`, installs `personal_assistant_relay` before
  `agent_out_message`, `personal_assistant_question` before `im_any_message_agent`,
  and `personal_assistant_startup` for the boot-completed event (or repairs their
  positions when they drifted), then validates and starts the page.
- `--no-rule` skips installing the router rules; `--no-start` installs the files
  without starting the page.
- `--status` reports the App, all three router rules, stored replies with
  their question/label/time sidecars, and the stop marker.
- The package recursively uploads and validates every required script under
  `scripts/` (root entry files plus `core/`, `chat/`, `assistant/`, `voice/`
  and `diagnostics/`) before starting the App; retired flat module paths are
  removed during install. If Markdown is missing at
  runtime the page falls back to plain text display. The helper start action
  checks every required script exists and compiles before starting.
- `--stop` closes the running page before the `--stop-timeout` limit (default
  25 seconds); `--start` validates and starts an installed page.
- Re-running the install updates an installed copy without deleting stored
  replies or configuration. Running the page blocks installation, so the
  helper closes it first by signaling the `stop` marker; close it on the device
  if it does not exit. Temporary automation rules, schedules, scripts and result
  files created for deployment are removed afterwards.

## Files

Scripts are organized by feature area under `scripts/`:

```text
scripts/
├── main.lua, relay.lua, question.lua, autostart.lua   # entry points
├── core/                                              # common helpers, paths, input, navigation
├── chat/                                              # Chat feature modules and controller
├── assistant/                                         # Weather/todo/capsule/music/coding/gif modules and pages
├── voice/                                             # TTS controller, shared amplifier, Dev voice prompt and worker
└── diagnostics/                                       # Device log modules
```

Module names use dots for folders (`chat.store` resolves to
`scripts/chat/store.lua`, `chat.notify` resolves to `scripts/chat/notify.lua`).

| Path | Purpose |
| --- | --- |
| `scripts/main.lua` | Page entry point and top-level coordinator: lifecycle, display/font setup, module wiring, TTS playback integration, GIF idle overlay synchronization and draw priority, polling timers and cleanup |
| `scripts/chat/config.lua` | Loads `config.json`, validates font/battery/screensaver/GIF-idle/start-page/refresh settings and applies launch-arg fallbacks |
| `scripts/chat/controller.lua` | Chat reply state: history, pagination, question toggle, Chat focus/TTS follow and replay, layout refresh and view state passed to the Chat renderer |
| `scripts/core/input.lua` | Gesture recognition, long-press detection, screensaver and independent GIF idle state machine (valid GIF suppresses the clock screensaver; first touch only exits); delegates taps, swipes and replay through callbacks |
| `scripts/core/navigation.lua` | Page instance creation, switching/cycling, menu state, page configuration hooks and shared assistant snapshot/page polling |
| `scripts/core/common.lua` | Shared standard-Lua/storage helpers: JSON access, text/UTF-8 normalization, finite numbers, file read and atomic replacement |
| `scripts/core/paths.lua` | Resolves the App script root and worker paths independently of the entry script that launched a job |
| `scripts/assistant/store.lua` | Shared device-local state (`assistant.json`): outer schema, raw-byte watcher, atomic section updates (including direct todo done and capsule processed writes), legacy migration, snapshot assembly and the module API used by the page, weather worker and `assistant_mcp` Skill |
| `scripts/assistant/weather_data.lua` | Weather section schema: validation, normalization, legacy migration, request shaping, cache results, URL derivation and snapshot fields |
| `scripts/assistant/todo_data.lua` | Todo section schema: validation, normalization, legacy migration, add/find/update/remove/clear/toggle operations, sorting and snapshot fields |
| `scripts/assistant/capsule_data.lua` | Capsule section schema: validation/normalization (single-line text up to 160 chars, up to 30 items), add/find/update/remove/clear-processed/processed toggles, sorting and snapshot fields |
| `scripts/assistant/page_capsule.lua` | Capsule page module: lifecycle hooks, card list layout/pagination, card hit regions and direct open/processed toggling with save-failure notices, vertical page turning and page-index reset/clamping |
| `scripts/assistant/weather_refresh.lua` | Weather refresh scheduler: proxy URL configuration, refresh/backoff state, non-blocking worker launch/poll and section-only result merge |
| `scripts/assistant/weather_worker.lua` | Child job: bounded HTTP POST, JSON/schema validation and atomic weather-result write |
| `scripts/assistant/render.lua` | Generic drawing helpers, page frame/header/footer/message rendering, fixed-title "Choose" menu handle/paging slot/panel/card grid and hit regions; no weather/todo layout logic |
| `scripts/assistant/pages.lua` | Page registry and navigation metadata (ID, Chinese/English label, cycle participation); add new feature page modules here |
| `scripts/assistant/page_weather.lua` | Weather page module: lifecycle hooks, page drawing, weather metric/forecast layout and empty/error states |
| `scripts/assistant/page_todo.lua` | Todo page module: lifecycle hooks, list layout/pagination, checkbox hit regions and direct done toggling with save-failure notices, swipe page turning and page-index reset/clamping |
| `scripts/assistant/music_library.lua` | Music library scan: reads regular `.mp3` files under `<DATA>/music`, ignores hidden/temp/non-MP3 entries and subdirectories, sorts stably, and locates/refreshes tracks by filename |
| `scripts/assistant/page_music.lua` | Music page module: list/player views and pagination, tap controls, playback state machine, automatic next-track and list loop, TTS interruption saving position/pausing/releasing player and amplifier, TTS-idle conditional resume, external refresh/current-track removal handling and close cleanup |
| `scripts/assistant/coding_refresh.lua` | Coding monitor scheduler: derives `/v1/coding/status` from `tts_url` and polls continuously for the lifetime of the assistant App (first request fetches default detail, later ones use `?project=<id>` for the selected project), non-blocking worker launch/poll, bounded in-memory normalization of up to 16 project summaries and the selected detail, per-project progress baseline/seen tracking, one prompt per round selecting the newest updated project for auto-switch, 2.5 s refresh and 2–15 s failure backoff, age calculation and error states |
| `scripts/assistant/coding_worker.lua` | Child job: bounded GET of the Hub coding snapshot (32 KiB cap, 4 s timeout, optional `project=<id>` query parameter mapping 404 to `project_not_found`) returning only a flat scalar table with the raw JSON body |
| `scripts/assistant/page_coding.lua` | Coding page module: lifecycle hooks, detail/project-list dual views and toggling, list pagination and manual tap switching, background progress updates raising a focus request and returning to detail on auto-switch, read-only development overview layout (session status/work mode/title, project branch/change stats, tool/file, permission, progress or user input), connection/stale/error/disabled states, footer age, detail and list long-press speech text builders, and prompt gating that skips playback while TTS/music is active |
| `scripts/assistant/gif_library.lua` | GIF package reader/validator: parses `/gif/active` and `manifest.json`, checks package name, dimensions, frame count, durations and frame file presence, and produces a library change signature |
| `scripts/assistant/page_gif.lua` | GIF page module: manifest-timed frame loop, single-frame load and immediate release after drawing, empty/invalid/load-failure states, overlay mode (`start_overlay`/`stop_overlay`), 2 s library scan and throttled poll redraws |
| `scripts/chat/theme.lua` | Shared warm light palette, spacing helpers and Canvas drawing primitives: rounded panels, header rule, footer capsule, battery icon and chevrons |
| `scripts/chat/layout.lua` | Computes adaptive title/meta/body/footer capsule geometry and wrapped empty-state layout for rectangular, rounded and circular screens |
| `scripts/chat/monitor.lua` | Samples optional battery, Wi-Fi and TTS status per page instance and tracks status changes |
| `scripts/chat/render.lua` | Presentation rules and all drawing: TTS/thinking status priority, labels, metadata/screensaver lines, reply/question/empty/thinking views, footer battery and chevrons |
| `scripts/chat/text.lua` | Shared UTF-8 text normalization, wrapping, glyph measurement, single-line normalization and fit helpers for the page |
| `scripts/chat/markdown.lua` | Display-only compact Markdown preprocessing; raw reply text is kept for TTS/replay |
| `scripts/chat/store.lua` | Reply, question, label and time sidecar store, pending questions, thinking markers, `chat_focus` marker, history pruning and stop marker |
| `scripts/question.lua` | Router rule action: store the latest incoming user question and mark the chat as thinking |
| `scripts/relay.lua` | Router rule action: pair the reply with its question, clear thinking and push it |
| `scripts/autostart.lua` | Router rule action: start the page when the device finishes booting |
| `scripts/chat/notify.lua` | Shared store and auto-open notifier for Agent replies and script pushes |
| `scripts/chat/battery.lua` | BQ27220 battery fuel-gauge reader for the footer charge level and charging state |
| `scripts/voice/sfx.lua` | Pre-rendered Dev progress voice prompts: picks one bundled WAV at random without immediate repeat, plays it through a dedicated `audio.player` and shared amplifier, cuts the amplifier immediately when playback ends to avoid idle hiss, polls playback, releases resources and degrades silently when unavailable |
| `scripts/voice/tts.lua` | Speech settings, resolve/priority/queue policy, automatic whole-reply retry, ordered segment queue and single-player reuse, speaker PA enable through the shared amplifier module and spoken marker |
| `scripts/voice/amplifier.lua` | GPIO4 amplifier singleton: owner reference-counted acquire/release, delayed (~100 ms) disable after the last release, main-loop poll and App-close cleanup, shared by TTS and the Music page |
| `scripts/voice/tts_worker.lua` | Child job for resolve policy queries and segment HTTP requests/downloads |
| `scripts/diagnostics/device_log.lua` | Wraps `print`, buffers bounded device logs and schedules non-blocking uploads |
| `scripts/diagnostics/device_log_worker.lua` | Child job that uploads one device log batch to the LAN TTS service |
| `launcher.json` | Launcher manifest (`foreground`, visible, optional default args) |
| `assets/icon.jpg` | Launcher icon |
| `assets/coding_update_1.wav` .. `coding_update_6.wav` | Pre-rendered Dev progress voice prompts rotated randomly without immediate repeats |

Deployment helpers live in [`deploy/`](../deploy) so they stay outside the App
package.

Replies are stored under `<DATA>/data/personal_assistant/replies/` as
`reply_<uptime ms in hex>.txt`, with optional matching
`question_<same stamp>.txt`, `label_<same stamp>.txt` and
`time_<same stamp>.txt` (Unix epoch seconds) sidecars written first. Each file
is written as `.part` and renamed only when complete, so the page never reads a
half-written file. Older reply groups and sidecars beyond `history_limit` are
pruned once a newer reply is committed. Pending questions live under
`<DATA>/data/personal_assistant/pending/` and per-chat thinking markers live under
`<DATA>/data/personal_assistant/thinking/`, both keyed by channel and chat; markers store
the uptime millisecond timestamp and expire after 120 seconds. Chat focus is a
single marker file `<DATA>/data/personal_assistant/chat_focus` written after each new
reply and consumed by the running or newly started page. The single device-side
assistant state file is `<DATA>/data/personal_assistant/assistant.json` (validated,
atomically replaced, no BOM); the weather worker writes its transient
validated response to `<DATA>/data/personal_assistant/assistant_weather.json` before the
page merges it. A legacy `<DATA>/data/personal_assistant/assistant_snapshot.json` is read
only for one-time migration when `assistant.json` is missing or empty. The
optional font, history, screensaver, start-page, assistant refresh and TTS
overrides are stored beside them at `<DATA>/data/personal_assistant/config.json` and are
not part of the App package. Voice
playback keeps at most two active segment files in the PSRAM `/ramfs` when
available (falling back to `<DATA>/data/personal_assistant/tts/`; the playing audio and
one prefetched segment), records the last fully played reply name in
`<DATA>/data/personal_assistant/tts_spoken`. The GIF page reads `<DATA>/gif/` (on the device `/sdcard/gif/`) with
`active`, `<package>/manifest.json` and `fNNNN.jpg`, uploaded/replaced/deleted
by the admin console's Device -> GIF sub-tab; the original GIF is stored on
neither the device nor Hub persistent storage. The Music page only reads
`.mp3` files under `<DATA>/music/` (on the device `/sdcard/music/`) and never
writes or modifies `assistant.json`; the directory and files are typically
managed by the admin console's Device -> Music sub-tab via the device
`/api/files` endpoints, and a missing or empty directory shows the empty state.

## Notes

- All input comes from IM: the page has no input page, does not record audio
  and does not access IM itself. Capsules are captured and edited only through
  Agent conversation; the page only toggles an item's processed state by tap.
  Voice playback only speaks stored Agent replies and scheduled-task pushes; it
  never speaks the user question. All conversation stays in IM.
- Assistant data is device-local: weather settings/cache, todos and capsules
  live only in `<DATA>/data/personal_assistant/assistant.json` and are managed
  through conversation by the device Agent (`assistant_mcp` Skill); the web
  console has no assistant-configuration tab, though its Device -> Music
  sub-tab manages MP3 files under `/sdcard/music` and Device -> GIF manages
  the frame package under `/sdcard/gif`. Weather refresh uses the stateless same-host
  `POST /v1/assistant/weather` proxy derived from `tts_url`; the device stores
  no third-party URL, API key or credential. The Coding page and `coding_mcp`
  Skill read the Hub's read-only `GET /v1/coding/status` snapshot derived from
  the same `tts_url` origin; the device keeps at most 16 project summaries and
  the selected project's full detail in memory only, never
  writes it to `assistant.json`/result files, and does not store source code,
  diffs, full conversations, shell commands or Hub credentials. Long-press
  speech on Coding sends only that bounded snapshot summary to the configured
  TTS service for synthesis; the summary text is not logged or persisted.
  Without configured local data the assistant pages show their empty/error state.
- A publish interrupted by power loss can leave a `reply_*.txt.part` or
  `question_*.txt.part` file. It is never displayed and does not affect later
  replies.
- Rules are stored with the router configuration, so they survive reboots, and
  the startup rule opens the page after each boot. A data reset also removes
  the App; re-run `deploy/http_deploy.py` afterwards.

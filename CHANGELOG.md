# Changelog

## v1.5.4 - 2026-12-29

Millivolt v1.5.4 attaches the overlay faster when you switch windows or Alt-Tab between games and keeps overlay alignment steady across Size levels.

### Overlay

- **Switching between games** attaches the overlay right away when you Alt-Tab back to a game already seen during the session, instead of waiting for it to be re-detected, and keeps the overlay visible while Alt-Tab is held down.
- **Window focus changes** react within a fraction of a second instead of waiting for the next slow reading, while skipping extra sensor reads when clicking between desktop apps.
- **New game windows** begin collecting frame samples as soon as they start drawing, so the overlay appears and fills in its FPS readout sooner.
- **Top Bar and Minimal** match the left and right edge padding at three FPS digits (using the left inset for a fourth digit) and keep the leading FPS number on the same baseline as its label across all Size levels, with content centred inside the surface on every layout.

## v1.5.3 - 2026-12-28

Millivolt v1.5.3 makes the overlay take up less space and keeps readings steady.

### Overlay

- **Classic Compact** gets narrower when you turn off readings. GPU and CPU values stay aligned even when one row has an extra reading.
- **Top Bar** keeps readings in place when numbers gain or lose a digit or a sensor becomes unavailable.
- **Minimal** centres the FPS number vertically and gives it less space on the left. Minimal and Top Bar now default to 50% opacity. Saved layouts keep their opacity.
- **In games** keeps the overlay in place when you take or cancel a screenshot with Windows+Shift+S.

### Installer

- **Choose Components** marks matching versions of PresentMon and the PawnIO driver as already installed and disables their downloads.

## v1.5.2 - 2026-12-27

Millivolt v1.5.2 lets you choose which overlay presets to cycle through and makes the Top Bar easier to read.

### Overlay

- **Preset cycle** keeps only the layouts you want. You can remove any layout as long as one remains. Classic Compact, Top Bar and Minimal can each be added back with their default settings.
- **Top Bar** spaces GPU and CPU readings evenly and keeps VRAM and RAM close to their values. Frame time and voltage labels also have more consistent spacing.

### Desktop

- **Auto-tune**, **Benchmark** and **Stress test** use the same flat cards as Tuning. Icons and aligned headings replace the illustrated backgrounds on setup and result cards.

## v1.5.1 - 2026-12-27

Millivolt v1.5.1 refines the Alpine desktop layout with sans-serif headings, grouped sidebar navigation, calmer preset rows and a clearer active profile card.

### Design and navigation

- **Sans-serif display headings**: Page titles and the active profile heading now use the same sans-serif font as the rest of the app.
- **Grouped sidebar and title-bar Overlay switch**: The compact left sidebar groups pages under **UNDERVOLT** (**Tuning**, **Auto-tune**), **TEST** (**Benchmark**, **Stress test**) and **APP** (**Overlay**, **Updates**, **Settings**), and the **Overlay** toggle now sits in the title bar beside **Undervolt** so every sidebar item stays uniform.

### Tuning and profiles

- **Calmer preset rows**: **Efficiency**, **Balanced** and **Performance** under **Choose a preset** now use flat, high-contrast rows with subtle per-goal icon accents and light hover or selection tints instead of illustrated banners.
- **Clearer active profile card**: The active card in **Custom profiles** now carries a stronger accent border and faint background tint so it stands out at a glance.

## v1.5.0 - 2026-12-27

Millivolt v1.5.0 has a new look with **Dark** and **Light** modes, keeps your profiles and switches closer at hand, and is stricter about what counts as a passed stress test or a fair comparison.

### Highlights

- **New Alpine design**: Every page has a calmer layout, in **Dark** or **Light**, with a **Glorp** (green), **Blorp** (blue) or **Plorp** (purple) accent.
- **Quick access**: The **Undervolt** switch and your favorites are in the title bar, and the overlay switch is in the sidebar's **Overlay** button.
- **More reliable results**: Incomplete stress tests no longer pass, and benchmarks only compare runs that belong together.

### Removed or changed

- **Themes**: Glacial, Graphite, Obsidian, Classic and the separate overlay theme are gone. Millivolt opens in **Dark** with **Glorp**, and the overlay stays dark in both modes.
- **Focus curve editor**: The editor is removed. Saved adaptive profiles still work, including **Capture** and **Rebuild**. Use **Auto-tune** or **New profile** for new settings.
- **Older stress-test passes**: A pass that stopped short or lacks enough checks no longer counts, so some profiles may need a new stress test.

### Design and navigation

- **Appearance**: Choose the mode and accent under **Settings** → **General** → **Appearance**. The window also fits smaller screens.
- **Voltage color in the overlay**: The voltage matches your accent. To keep one color, pick it under **Overlay** → **Appearance** → **Voltage color**.
- **Favorites**: Click the active profile in the title bar to switch between favorites or change the list. Editing the list applies nothing.
- **Last minute of readings**: **GPU** and **Power** in the footer open a graph with the minimum and maximum.
- **Keyboard use**: Sliders and more controls work from the keyboard.

### Tuning and profiles

- **Presets and profiles together**: Custom profiles are cards beside the presets on wide windows, each with its settings, results and stability on a few plain lines. **Export** and **Delete** for one profile are in its editor. The list view is gone.
- **The active profile stays accurate**: The name and voltage follow what is applied to the card, even after you edit the saved profile. Favorites and Stream Deck keys apply the latest saved settings.
- **Warning after a failure**: Millivolt warns you before everyday use of settings that failed a stress test on this card.
- **Fairer import checks**: An imported pass stays valid after a driver update, a later failure overrides it, and importing a profile no longer restricts the same settings if you already had them.
- **Fuller backups**: **Back up** includes your accent and ignored games.

### Benchmark, stress test and Auto-tune

- **Setup and results side by side**: All three pages share one layout during a run. **Stop** replaces **Abort**.
- **Temperature and power graphs**: A running test graphs both from its start, up to the last 10 minutes, so you can see whether your card's temperature levels off.
- **Stricter stress tests**: A pass needs the full duration, frames in every phase and enough calculation checks. A calculation error during warm-up also fails the run.
- **The right graphics card**: The built-in tests check that they run on the card you tune, and a paused queue stays paused if the card changed. Two identical cards can't be told apart.
- **Comparisons within one game**: A queue only compares runs from the same game. Older mixed queues keep their runs without a comparison.
- **Cleaner captures**: Captures with gaps over 2 seconds are rejected, and a quick capture is discarded if the tuning changes while it records.

### Stream Deck and command line

- **Clearer keys**: Keys for one profile show progress, **Stock** shows when it is active and can interrupt a switch, and the capture key shows **Saved**, **Not saved** or **Cancelled**.
- **Safer `auto-apply set`**: Settings you leave out keep their values, and `--enabled false` and `--on-resume false` work.

### Fixes

- **Shortcuts with Shift and a number**: They record correctly on every keyboard layout.
- **Function-key shortcuts**: **Settings** says when a shortcut such as F9 keeps that key from your games. F12 asks for **Ctrl** or **Alt**, because Windows reserves it.
- **Visible errors**: Millivolt shows when a setting could not be saved, and when a favorite or reset from the tray or a shortcut fails.
- **Gaming time**: **Track record** starts counting at 20 FPS and 30% GPU usage, so slow desktop windows no longer count as play.
- **Startup apps**: A new row in **Settings** opens the Windows page where sign-in start can be blocked.
- **Crash counting**: One driver reset while the everyday profile is being applied counts once, so it no longer turns on Safe Mode by itself.
- **Everyday profile at sign-in**: A new everyday profile that failed to apply is not applied at the next sign-in, and **Reset to Stock** also cancels an apply that is still waiting.
- **After Auto-tune or a benchmark**: If your earlier tuning can't be confirmed afterwards, the card goes to Stock.
- **Deleted profiles**: They no longer stay selected for the next benchmark.
- **Cleaner overlay**: The overlay updates at a steadier pace with lighter text shading, the mV logo lines up with its number at every size, and Top Bar matches Classic Compact's text size and stat order (usage before temperature).
- **Crash details**: If Millivolt crashes, its local log records where. It holds no personal data and stays on your PC.

## v1.4.1 - 2026-12-26

Millivolt v1.4.1 hardens GPU state tracking, test restoration, telemetry, overlay recovery, component rollbacks and the installer so every surface stays accurate when something fails.

### Safety and recovery

- **Driver-reset monitoring health**: If Windows driver-reset monitoring stops working, Millivolt pauses automatic everyday applies, shows a warning under **Settings** → **Safety**, keeps **Reset to Stock** available, and resumes once monitoring recovers.
- **Safer tuning state and crash counting**: The service refuses tuning changes for cards other than the first GPU, rolls back to confirmed Stock if saving an everyday profile fails, checks hardware state on same-boot restarts instead of assuming Stock, and counts driver resets accurately across clock changes and shutdowns.
- **No duplicate commands**: A lost reply between the app and the service no longer sends a profile change twice.

### Benchmarks, stress tests and Auto-tune

- **Manual changes always win**: Benchmarks and stress tests now check a service-issued change counter before restoring settings, so a manual **Reset to Stock** or profile switch (even to identical settings) is never overwritten by **Finish here** or recovery. Pending restores survive service outages and retry safely.
- **Driver-recovery protection**: Stress tests now use the same offscreen keepalive process as Auto-tune to help the graphics driver recover cleanly after a reset, while built-in benchmarks stay unchanged for score comparability. Auto-tune confirms this protection is running before each trial and pauses with a reason if it is unavailable.
- **Smarter Auto-tune recovery**: Hard hangs (unexpected restarts) and driver resets during an Auto-tune trial now count as instability rather than skipped trials, workload start-up errors keep the trial queued without counting against the setting, and Auto-tune never restores a previous custom profile harder than one that failed.
- **Safer saved queues**: Unstable benchmark results save before the post-reset idle wait, and damaged saved queues are set aside without losing completed results.

### Overlay and telemetry

- **No frozen readings**: When sensor readings stop arriving for 5 seconds, the desktop app, overlay and Stream Deck plugin clear the old values instead of showing them as live.
- **Recovers after a driver reset**: The overlay and the **Overlay** page preview recreate their renderers in place after a graphics driver reset, and the overlay and preview frame-time graphs stay in sync.
- **Steadier clocks and game tracking**: Overlay timing and sensor intervals ignore Windows wall-clock step-backs, a brief PresentMon disconnect keeps the running game tracked, and **Track a specific game** stays in memory only and clears automatically when that process exits.

### Components and installer

- **Safer component rollbacks and updates**: Failed PawnIO module rollbacks keep the working modules, PawnIO driver rollbacks check both setups before uninstalling, a failed first module install stays removed, damaged component lists heal from a matching signed copy, and **Updates** clears **Needs attention** after a successful rollback.
- **Cleaner upgrades and silent installs**: Setup stops before replacing files if Millivolt or its service cannot close, writes the uninstaller before service setup and restarts an existing service on failure, skips redundant PresentMon reinstalls when healthy, requires x64 Windows 10 22H2 or Windows 11, and no longer blocks silent installs on message boxes.

## v1.4.0 - 2026-12-26

Millivolt v1.4.0 makes the overlay smaller, steadier and quicker to follow your game, and hardens service security, tuning safety and status reporting.

### Overlay

- **Slimmer Classic Compact**: The card takes about half the space it did and lets more of the game through. GPU and CPU have one line each, and VRAM, RAM and your voltage share the last one.
  - Saved corner cards get the new design and keep their position, size, readings and order.
  - **Opacity** starts at the new, lighter setting unless you already changed it.
  - A new **Usage bars** option on the **Overlay** page puts the bars back under the GPU and CPU rows (off by default).
- **Easier to read over any game**: Text keeps its full brightness in every layout, and a dark edge and a soft shade set it apart from the game behind it. **Opacity** now fades only the background.
- **Better tracking with In games**: The overlay now follows games cleanly without getting in the way of other windows.
  - **Games in a window**: The overlay sits inside the game's window, moves with it, and stays visible while you use another window next to it.
  - **Window order**: Any window you open over the game now covers the overlay too. **Always on** still stays above everything.
  - **Faster show and hide**: The overlay appears sooner when you start or switch to a game, and hides together with the game when you close or minimize it. Millivolt touches the game no more than before.
- **Steadier numbers and frame-time graph**: Readings no longer jump with every frame, and the graph stays smooth across every screen.
  - **1% low and CPU usage**: The 1% low covers the last 10 seconds instead of 1, and CPU usage averages the last 2 seconds. Both values match in the app, on the overlay and on Stream Deck, while benchmark results are calculated as before.
  - **Frame-time graph**: The line no longer shimmers as it moves, reaches the right edge, and scales each slow frame to its length. When the overlay returns, the graph already shows the last 5 seconds.
- **The mV logo stays in place**: It stands to the right of **Stock** and every other state, matching how it appears after a voltage.

### Safety and reliability

- **Better protected service**: If other programs could have changed the service's data folder, setup moves it aside and starts with a new one. Access to the service from other programs is stricter. Damaged tuner or CPU-sensor module files now show **Repair**, while **Reset to Stock** falls back to the previous or bundled tuner copy.
- **Safe Mode and sleep**: Sleep no longer counts toward crash-free uptime or gaming hours, stress tests and benchmarks keep the PC awake while running, and Safe Mode retries a failed Stock reset.
- **Responsive emergency reset and Quit**: The emergency reset shortcut works even when sensor readings are stuck, **Quit** no longer hangs, and your shortcuts work again after you switch **Settings** tabs while recording one.
- **Benchmarks respect manual changes**: **Finish here**, **Resume**, and startup recovery no longer turn a switched-off everyday profile back on.
- **Stricter Auto-tune margins**: Auto-tune now tests a finished result again when a later failure shows that its margin is too small, and is more careful after an interrupted test. An unfinished search from an earlier version continues with the older checks, so start a new one to use these.

### Help

- **Open logs folder**: Under **Settings** → **General** → **Help**, one button opens the logs of the app and its service. They stay on your PC.
- **Report a bug**: Choosing **Report a bug** opens the bug report form on GitHub. Millivolt sends nothing itself.

### Fixes

- **Sliders are saved**: A new **Size**, **Opacity** or **Distance from edge** is saved when you let go of the slider. In v1.3.1 it could be lost if you closed Millivolt without changing anything else.
- **1% lows come back**: Turning **Frame rate** off and on again on a corner card brings back **1% lows** too, and turning **Frame rate** off stays off when switching shapes.
- **Even spacing**: A card with a single row has the same space above and below it.
- **Game detection and overlay status**: Games whose names start with common app words (such as *Zenless Zone Zero*) are now detected, the overlay returns above games that switch to fullscreen, hung games show `n/a` instead of a frozen frame time, and the **Overlay** page updates immediately when visibility or errors change.
- **Honest GPU status**: The tray, title bar, footer, sidebar, overlay badge, Safety tab and failed-everyday banner now show unconfirmed or unavailable states instead of claiming Stock, and the title bar shows the sign-in countdown instead of "Benchmark running".
- **Tuning input and everyday edits**: Editing your everyday profile while it runs **Until reboot** also updates the settings applied at sign-in, and memory offsets accept decimal commas (for example `1,5`).
- **Backups and exports**: Backups from v1.4.0 remain readable in v1.3.1 (setting edited v1.4.0 overlay layouts aside), and exported Auto-tune runs no longer include the graphics driver version.
- **Safety tab layout**: **Active now** and **Next boot** sit side by side again, and **Reset to Stock** under **Settings** → **Safety** shows **Resetting…**.

## v1.3.1 - 2026-12-23

Millivolt v1.3.1 protects your profiles, settings and crash protection from files that a freeze or power loss can damage.

### Safety

- **Tuning stays available after a damaged file**: Millivolt's service now starts when its everyday profile, crash history or apply marker is damaged. Before, the service stopped and tuning stayed unavailable until you deleted the file as administrator.
- **Nothing is applied on a guess**: If your everyday profile or the crash history had to be restored or is lost, the card stays at Stock until you turn **Undervolt** on. **Reset to Stock** works as usual.
- **Interrupted applies still count**: If the PC froze while your everyday profile was being applied, Safe Mode counts it even when the freeze also damaged the marker file.

### Settings and profiles

- **Custom profiles survive a damaged file**: Millivolt keeps a second copy of its settings, custom profiles, overlay layouts and gaming hours, and uses it when the first can't be read. Before, it started with default settings and overwrote the damaged file, including your custom profiles and favorites.
- **Nothing is overwritten**: A file that Millivolt can't read stays in the same folder under a new name. The same goes for a file from a newer Millivolt version, for example after you install an older one.
- **Saved safely**: Settings, profiles and test results are written to disk completely before they replace the old file.
- **Says what happened**: A message at the top of every page says what was restored or lost, until you choose **Dismiss**. If something is lost, it names the kept file, and **Open folder** shows it.
- **Updates wait for you**: If your update settings are lost, **Install vetted updates automatically** turns off and the message says so.

## v1.3.0 - 2026-12-23

Millivolt v1.3.0 detects games and shows their FPS on a virtual display, for example when you play from another place through Parsec.

### Overlay and monitoring

- **Games on a virtual display**: Millivolt now detects a game that fills a virtual display, such as the one Parsec adds, and the overlay shows its FPS, 1% low, frame time and graph. Before, the game wasn't detected there, so an overlay set to **In games** stayed hidden.
  - It can take a few seconds after you switch to the game. **Overlay** then shows the game with "on a virtual display".
  - The FPS is what your PC renders. Stutter or lost frames in the stream itself don't show in it.
  - It needs **Intel PresentMon**, like FPS on a real monitor, and adds nothing to the game: no injection, hooks or memory reads.
  - In-game benchmarks still need a real monitor, and Millivolt says so when you start one on a virtual display.
- **Voltage with one mV**: The overlay shows your undervolt as the voltage followed by the mV logo. Before, it showed the logo and then "835 mV". In **Classic Compact**, **UNDERVOLT** is on the left and the voltage on the right, like the other rows.
- **Clearer GPU and CPU rows**: In **Classic Compact**, the usage percentage now stands on the left, where its bar starts, and the temperature on the right. The percentage and the clock speed are also larger and brighter.

### Benchmark

- **CSV exports name their source**: The first line of a CSV export ends with the Millivolt version that measured the session and, when known, the graphics driver version. The columns are unchanged.

### Privacy

- **Logs leave out your Windows user name**: File paths in Millivolt's log files now show `<user>` instead of your name, so a log is safer to share in a bug report. The logs stay on your PC, as before. Older log files keep their paths until Millivolt deletes them; it keeps the 14 newest files of each log.

### Components

- **simple-nvidia-undervolt 1.0.11**: Millivolt includes the newest version of the tool that applies your undervolt. It writes the same settings to the card as 1.0.10.

## v1.2.4 - 2026-12-21

Millivolt v1.2.4 puts your card back to Stock after a graphics driver reset, keeps imported stress-test passes and lets you rebuild adaptive profiles after a new Stock capture.

### Safety

- **Back to Stock after a driver reset**: If the graphics driver resets while your everyday profile is in use, Millivolt now returns the card to Stock right away. Before, the profile was paused for the next sign-in but stayed active on the card until a second reset turned on Safe Mode.
- **Says what happened**: **Tuning** shows that the driver reset and that **Undervolt** is off, with **Improve stability** and **Stay at Stock**. Your profile stays saved. Turn **Undervolt** on to use it again.

### Profiles

- **Imported passes are kept**: A stress-test pass that comes with an imported file now stays with the profile. It shows as **Stress test passed** and is included when you export again. Before, the profile showed **Needs a stress test**, and the pass was missing from your next export.
  - If you already imported a file with v1.2.1 to v1.2.3, import it again to add its passes.
- **Newer failures count**: If a profile failed a stress test on this PC after the pass in the file, the import no longer calls it ready.
- **Rebuild adaptive profiles**: A profile from the **Focus curve editor** fits only the Stock curve it was made from. After a new capture, for example after reinstalling Windows, choose **Rebuild** on the profile and run a stress test. Before, it failed with "reference changed" or was skipped by the import.
- **Capture asks first**: **Capture** tells you when saved adaptive profiles need a rebuild afterwards.

## v1.2.3 - 2026-12-21

### Fixes

- **Cards and Table stay beside the results**: On the **Auto-tune** page, the **Cards** and **Table** switch now lines up with the right edge of the results, and the note next to it wraps onto more lines. Before, the note stayed on one line and pushed the switch past the result cards.

## v1.2.2 - 2026-12-21

Millivolt v1.2.2 lets Auto-tune finish on its own instead of pausing for a measurement it can repeat.

### Auto-tune

- **Measures again before pausing**: When a measurement comes back incomplete, Auto-tune measures the same settings again right away. It pauses only if the second measurement is incomplete too. A failed check or a graphics driver reset still counts as a failure, as before.
- **Longer warm-up for comparisons**: A comparison waits up to 2 minutes for the card's temperature to settle. Before, it waited 1 minute and then paused the run, which happened after **Efficiency** because its verification lets the card cool down.
- **Clearer pause message**: When Auto-tune pauses, it says why, for example "The GPU temperature did not settle before the comparison."
- **Paused runs continue**: A run that v1.2.1 paused continues with these changes when you choose **Resume**.

## v1.2.1 - 2026-12-21

Millivolt v1.2.1 brings your tested profiles back after a Windows reinstall without another stress test, exports single profiles, lets you reorder cards, animates switches and shows errors where you can see them.

### Profiles

- **Tested profiles come back ready**: **Export** and **Back up** now record which profiles passed a full stress test on your graphics card. Import the file on the same card, for example after reinstalling Windows, and those profiles work with **Every day** straight away. A file from another card still needs a stress test.
  - Files exported before v1.2.1 don't include this, so their profiles still need one stress test each.
  - The file holds only a check value for your card, made with a random value new to each file. It doesn't include your card's identifier, and two files can't be linked to each other.
- **Driver updates**: An imported profile that passed a stress test on this card stays ready after you change the NVIDIA driver, like the profiles you make yourself.
- **Export one profile**: The export button on a profile, next to its favorite star, saves just that profile with its history and stress-test pass.
- **Profile buttons**: The favorite star, export, edit and delete buttons are larger and sit together: beside the name on a card, and at the end of a row in **List**.
- **Reorder cards**: Drag a card by the handle before its name to reorder **Custom profiles** in **Cards**, as in **List**.
- **Save dialogs list one file type**: **Export**, **Back up**, a past Auto-tune run's **Export** and benchmark exports show only `.json` (or `.csv`) files, add the extension when you leave it out and ask before replacing a file.
- **Edit beside the card**: In **Cards**, a profile's edit form opens right below its card, the card is outlined while you edit it, and the page scrolls to show the whole form.

### Appearance

- **Switches slide**: Switches throughout the app slide and fade between off and on instead of changing at once.
- **Switch color**: A switch that is on uses the same deeper blue in every theme. In **Glacial** and **Graphite** it was a pale blue.

### Fixes

- **Errors stay in view**: The **Something went wrong** banner stays at the top of the window instead of scrolling away with the page. Before, **Every day** on a profile further down **Tuning** seemed to do nothing.
- **Clearer messages**: **Try** on an imported profile before the card's Stock curve is saved now says to choose **Capture** under **Advanced** > **Stock reference**, instead of "validation error: validation error: No saved reference curve for this graphics card." Apply errors no longer start with "validation error:".

## v1.2.0 - 2026-12-20

Millivolt v1.2.0 adds adaptive curves with a Focus curve editor, a faster Auto-tune, a more careful Cold Current II benchmark, guided Improve stability, settings backup and an emergency reset shortcut. In the tray, Millivolt now uses less memory and CPU.

### Tuning and profiles

- **Adaptive curves:** After you choose Efficiency, Balanced or Performance and a **Strength** on **Tuning**, an adaptive preview builds a curve from your card's saved Stock curve. Low clocks stay at Stock and the offset rises toward the target. The **Classic preset** controls keep their original settings.
  - **Focus curve editor** shows the proposed curve. Drag or type a target voltage and clock, use **Undo**, **Redo** and **Reset**, then **Save as copy**, **Try until reboot** or **Use every day**.
  - `millivolt-cli apply --adaptive --mv <mV> --mhz <MHz>` applies an adaptive curve from the command line.
- **Custom profiles** show as **Cards** or a **List**, and Millivolt remembers the choice. Every card shows the measured change against Stock, or **Not compared with Stock yet**, and says whether the profile passed a stress test, was verified by Auto-tune, still needs a stress test or was imported.
- **Import** and **Restore** filter the file list to `.json` files. Before you choose **Confirm import**, the profiles an import adds show faded with a **New** badge after your saved ones, and a name you already use gets "(imported)". When a file holds only profiles you already have, **Close** replaces **Confirm import**.
- **History** in the profile editor shows earlier settings alongside the current profile. **Restore as copy** saves a separate profile without applying it.
- Verification badges reflect the current settings, GPU, driver and workload. A later failed stress test replaces a previous pass. Stock comparisons show the source and date of the latest compatible measurement.
- An imported profile has to pass a stress test on this PC and driver before it can become your everyday profile.
- **Everyday profile after a crash:** A detected driver reset during everyday use now pauses your everyday profile, just like switching **Undervolt** off, instead of applying it again. Turn **Undervolt** back on when you're ready. Driver updates and reloads without a reset still apply it again.
- When the NVIDIA driver version changes, **Tuning** says so and suggests a stress test, because your profiles were checked on the earlier driver.

### Auto-tune

- **Auto-tune is faster** with the same safety margins and result goals:
  - Each setting is screened for 45 seconds instead of a minute, with the same heavy load that is scored.
  - The clock search ends once a setting draws more power than Stock.
  - Auto-tune tries the memory limit first and checks a lower offset for a better result. It checks memory integrity again with the final settings.
  - Verification can finish after three minutes at Stock memory when readings settle away from failures. A memory overclock always gets five minutes.
  - If a measurement is incomplete, **Resume** retries it. A confirmed failure still counts if you stop during driver recovery.
  - On an RTX 5070 Ti, all three goals took about 43 minutes instead of 49.
- **Past runs** shows imported results separately. They do not verify settings on this PC.
- You can save a verified result while the search is paused.
- Results show as equal **Cards** or a **Table**. None is marked as recommended.
- A result whose power is within the measurement noise of Stock's (2 %) says **Same power as Stock** instead of a small percentage, on its card, in the table and in its saved profile's description. The vs-Stock badges on **Tuning**, which end in "vs Stock", say **Same power**.
- **Stop** no longer skips the setting being tested. **Resume** tests it again.
- After a test setting resets the graphics driver, the next trial waits until the card is idle again, so the search no longer stops right after an expected reset.
- A test setting that freezes the graphics card counts as failed even when Windows reports no driver reset, so the search carries on instead of pausing.
- A failed Auto-tune trial no longer leaves the card stuck until Windows restarts. Millivolt keeps the card lightly busy beside each test, which keeps the graphics driver's recovery short, and keeps the PC awake until the search ends. Your displays can still turn off.
- The start screen also says that fans get loud and the card may whine or buzz under load.
- **Improve stability** asks what went wrong and shows a temporary copy of the profile to review before testing. If the problem also happens at Stock, it suggests checking the driver and running a Stock stress test first. It opens from a custom profile, a failed stress test or Auto-tune.

### Benchmark and stress test

- **Cold Current II** reports FPS for general rendering, shader, memory, geometry and mixed loads. Results from earlier versions keep their original workload name.
  - Press **H** to cycle the **Cinematic**, **Compact** and **Detailed** HUD layouts. **Hide HUD** clears the readings, and the controls return when you move the pointer. Millivolt remembers the layout, HUD visibility and window placement.
- A built-in comparison with Stock needs at least two rounds. **Within 1%** means the estimated range fits inside that margin, and **Inconclusive** means the test couldn't establish a difference or a close match. History compares Stock only with tests from the same card, driver and workload. Millivolt keeps a hash of the GPU identifier and the driver version on your PC for this check.
- **Benchmark** and **Stress test** make picking a profile simpler. Your saved profiles are buttons, with the everyday one marked **Everyday**. The presets fold away under **Presets** as one row of strengths per goal, and open by themselves when you have no saved profiles or a preset is picked.
- On **Benchmark**, earlier results are in a menu next to **Results** instead of a row of buttons.
- Benchmarks, stress tests and **Past runs** show the Millivolt version that recorded them.
- If a test process hangs inside the graphics driver, Millivolt stops waiting for it after 10 seconds instead of becoming unresponsive.
- A benchmark, stress test or Auto-tune now starts while Millivolt checks for component updates, and the check no longer pauses a running Auto-tune. Installing, rolling back or removing a component still waits until it finishes.

### Settings and safety

- **Settings** has four tabs: **General**, **Safety**, **Games & sensors** and **Controls**.
  - **Safety** shows what is **Active now** and what happens at the **Next boot**. **Safe Mode** explains why it turned on and what leaving it does.
- An **Emergency reset to Stock** shortcut can be assigned under **Settings** > **Controls**. It works in games, in Safe Mode and with **Tuning only** on. It has no key until you choose one.
- **Back up** under **Settings** > **General** saves your profiles, favorites, themes, overlay layouts and keyboard shortcuts to a file you pick. **Restore** keeps your **Emergency reset to Stock** shortcut, shows what changes first and never applies GPU settings, replaces a saved profile or changes automatic tuning, Safe Mode or verification.
- Every control can be reached with **Tab** and **Shift+Tab**, and the focused control is outlined.
- The **Card family** menu under **Tuning** > **Advanced** and the display menu on **Overlay** open above their button when there isn't room below, so no entry is cut off at the bottom of the window.
- On **Overlay**, **Minimal** now shows **Edited** and offers **Reset** like **Classic Compact** and **Top Bar**, all three default to a 6 px distance from edge, returning settings to defaults clears **Edited**, and **Reset** sits in the **Preset** header so the preset list doesn't shift.

### Performance

- While Millivolt sits in the tray, it releases its graphics resources and uses about a third less memory and less CPU, especially with high-refresh-rate displays. Opening the window from the tray takes slightly longer.
- Logs keep two weeks of daily files, and new benchmark result files are about a third smaller.

## v1.1.2 - 2026-12-18

Millivolt v1.1.2 updates a PawnIO driver that another app installed, and says what **Tuning only** leaves in place.

### PawnIO

- **Updating an older PawnIO**: **Update** on the **PawnIO driver** row now replaces an older PawnIO, including one another app installed, such as a fan control app. It no longer stops after a brief "Downloading…".
  - **Update PawnIO?** asks first, because every app that uses PawnIO gets the new version.
  - Restart Windows when Millivolt asks, to finish the update.
  - **Repair** and **Roll back** on the PawnIO driver row work the same way and ask first too.
  - Millivolt never replaces a PawnIO that is newer than the version it has checked.
- **Errors where you click**: When installing, updating or removing a component fails, the reason shows under that component's row on **Updates**.

### Games

- **Tuning only and PawnIO**: When PawnIO is installed, **Settings** > **Games** and the **Overlay** page say that the PawnIO driver stays installed while **Tuning only** is on. **Open Updates** leads to **Remove** if a game blocks the driver.

## v1.1.1 - 2026-12-16

Millivolt v1.1.1 updates the Stream Deck plugin to v1.0.1.0.

### Stream Deck

- **Plugin v1.0.1.0** — The plugin is built with a newer version of its build tool, which includes security and reliability fixes. The keys look and work the same.
  - If you added the plugin from Millivolt v1.1.0, **Updates** shows **Update available**. Choose **Update in Stream Deck** to install it.

## v1.1.0 - 2026-12-16

Millivolt v1.1.0 adds Auto-tune to find and verify an undervolt for your card, a new Cold Current benchmark and a new Stream Deck plugin, alongside a redesigned desktop app and overlay.

### Tuning and appearance

- **Tuning** shows the active profile (with your card’s Stock and active voltage/clock curve once captured, plus measured FPS and power vs. Stock when available) above **Efficiency**, **Balanced** and **Performance**. Presets start unselected, show **In use** when applied, and can be clicked again to deselect. **Strength** opens all four levels with **Standard** selected by default. After a matching Cold Current benchmark, the preset shows how GPU power and FPS changed from Stock.
- Live GPU readings and **Reset to Stock** stay visible in the footer as you move between pages, while the active profile sits in the title bar.
- Switching **Undervolt** off or choosing **Reset to Stock** keeps the card at Stock across restarts. Millivolt remembers your everyday profile so you can turn **Undervolt** back on to restore it.
- You can choose **App theme** (**Glacial**, **Graphite**, **Obsidian** or pre-Glacial **Classic**) and **Overlay theme** (**Match app**, **Glacial**, **Graphite** or **Obsidian**) under **Settings** > **Appearance**.
- Each sidebar page remembers its own scroll position as you switch tabs. Clicking the active tab again returns to the top.
- History dates and times across **Benchmark**, **Stress test** and **Track record** now use your PC’s local time instead of UTC.

### Auto-tune

- **Auto-tune** measures Stock and searches for voltage and clock settings for your card. You can choose one, two or all three goals and see a time estimate before testing.
  - **Efficiency** aims for Stock speed at a lower voltage. **Balanced** aims for more FPS while saving power. **Performance** aims for the highest FPS within Stock’s power budget.
  - Balanced and Performance can also use faster memory when the card reports a usable limit and the tests measure a bandwidth gain.
  - Each result passes a five-minute stress test and a Cold Current comparison with Stock. A close result gets a second comparison.
- **Save your work and close games before testing.** The graphics driver can reset or the PC can freeze. After a restart, **Resume** continues a saved search.
- Results show FPS and power compared with Stock and highlight settings that differ from your everyday profile. You decide which results to keep.
  - **Save profile** adds a result to **Custom profiles** with an **Auto-tune** badge. **Favorite** also stars it. **Make it my everyday profile** applies your choice at sign-in.
  - **Past runs** lets you revisit completed searches with their full FPS and power comparison charts and Stock vs. Target clock curve, save or favorite any result, or export the verified profiles from one run.
  - **Improve stability** tests a larger voltage margin if your Auto-tuned everyday profile crashes in a game.

### Stream Deck

- **Updates** and **Settings** offer the Millivolt plugin (v1.0.0.0) as **Plugin only** and **Plugin + profile** for Stream Deck 7.1 or later. Pairing is automatic. **Import profile** adds the optional MK.2 layout later, with six GPU and CPU gauges, a Full graph FPS key and a key that applies Favorite 1 or restores Stock if the slot is empty.
- **Profile Switcher** can apply a fixed profile, show the current profile or cycle through selected favorites, Stock, saved profiles and compatible presets. A spinner shows when a switch is in progress. A checkmark confirms the new profile is active. **Until reboot** and **Every day** in Millivolt’s **Settings** control how long changes last.
- **Overlay Toggle & Preset Cycler** switches layouts or cycles through any two or all three visibility modes. Each key remembers its own selection of **Off**, **In games** and **Always on**.
- **Live Sensor Readout** shows GPU, CPU and frame readings. Pressing a key or turning a Stream Deck + dial changes sensors.
  - **Graph** offers three value positions, and **Full graph** centers the value over a soft graph with the sensor name at the top. Both show 15, 30 or 60 seconds of history.
  - **Gauge** shows the value inside an upright dial with the title above or below.
  - Each key has its own color and per-sensor limits. **Auto** uses blue for GPU, purple for CPU and amber for frame readings.
- **Benchmark Capture Trigger** starts or stops an in-game capture.

### Benchmark and stress test

- Built-in benchmarks and stress tests use **Cold Current**, a moving 3D scene set in a mountain station and turbine hall.
  - The window shows GPU readings and displays up to 60 FPS. **F11** switches to fullscreen.
  - **Hide window** keeps the test running. **Show window** brings it back. **Run in background** skips the window from the start.
- **Stress test** now offers **Stock** so you can test factory GPU and memory settings without clearing your everyday profile.
- During a benchmark or stress test, the clock and voltage caps appear below the profile name.
- Results distinguish windowed and background runs. Results and unfinished queues from v1.0.1 keep the original **Classic** workload.

### Profiles

- **Custom profiles** has its own section on **Tuning**. Drag saved profiles by their left handle to reorder them, and click **Try** to switch an active everyday custom profile to temporary use until reboot.
- **Export** and **Import** under **Custom profiles** and on the **Auto-tune** page save your custom profiles and favorites to a file and bring them back, for example from a cloud drive folder, so Auto-tune results survive a reinstall or a new PC. Importing never replaces a saved profile.

### Overlay

- **Off** stops the overlay process. Game identification and frame monitoring continue.
- **Tuning only** (on **Overlay**, under **Settings** > **Games**, or from the tray menu) also stops game identification, frame monitoring and in-game capture. Turning it off restores your previous overlay mode. GPU tuning, hardware readings and built-in tests stay available. Affected Stream Deck keys (frame readings, overlay controls and capture) show **Tuning only** while paused, while hardware readings, profile switching and layout cycling stay active. This setting leaves installed drivers and shared services running.
- The **Hide from screen recordings** option has been removed for game compatibility; visible overlays may appear in recordings, including on saved layouts.
- The overlay and its preview have a refreshed look with matching **Glacial**, **Graphite** and **Obsidian** palettes. Your saved layouts stay in place. Choose **+ Minimal** to add a small bar with FPS, frame time and its graph.
- Every change on the **Overlay** page edits the selected preset. A built-in preset you changed now shows **Edited**, and **Reset** beside the preset choices puts it back. The page now combines size, opacity, bar style and distance from edge under **Appearance** and groups toggles under **Metrics**, moving orientation and **Save as new preset** into **More options**.

### Keyboard shortcuts

- **Ctrl+Shift+O** switches between **Off** and your last enabled overlay mode by default. **Cycle modes** under **Settings** > **Keyboard shortcuts** lets you choose a separate set of visibility modes for the shortcut.

### Setup and updates

- **Install PawnIO CPU sensors** on **Updates** installs the driver and its modules if you skipped them during setup. If the driver needs a restart, Millivolt installs the modules after Windows restarts or tells you if the driver still isn’t running. The command line offers the same action with `millivolt-cli components install-cpu-sensors`.
- **Choose Components** shows where Millivolt installs, lists optional download sizes and updates the space estimate as you select components. The installer and uninstaller now use the Millivolt icon.
- The uninstaller clears Millivolt’s taskbar jump list. **Uninstall options** keeps shared components and user data by default. You can remove Intel PresentMon, PawnIO, settings, logs and test results individually or with **Select all**. The Stream Deck plugin stays installed until you remove it in Stream Deck.
- Millivolt's version now starts with a **v**, such as **v1.1.0**, in the app, on the releases page and in the installer's name (`Millivolt-Setup-v1.1.0.exe`).

### Fixes

- Starting a benchmark or Stock test just after applying your everyday profile no longer risks counting a crash during the test against that profile in Safe Mode.
- The title bar shows **Stress test running** during a stress test instead of **Benchmark running**.
- The **Preset** choices on the **Overlay** page keep their size and position when you select one.
- Text fields no longer shift text slightly when moving the cursor or selecting text.
- Labels in icon buttons, badge rows, sidebar items, text fields and the footer now sit centered vertically.
- **Attached to edge** overlay bars now sit flush against the screen edge with no top gap, and the frame time readout (`ms`) updates smoothly alongside FPS instead of flickering on every individual frame.
- Millivolt now remembers the window’s size, position and maximized state across closes and restarts, and minimizing keeps the window on the taskbar while closing (`×`) hides it to the system tray.
- Setup no longer stops with "Millivolt could not prepare its protected storage" on PCs without the Microsoft Visual C++ runtime. Millivolt now includes the runtime it needs.
- The overlay no longer appears over Millivolt's uninstaller or other dialog boxes. This could happen in **In games** mode when Intel PresentMon wasn't installed.

## v1.0.1 - 2026-12-12

Millivolt v1.0.1 puts your everyday profile back after a graphics driver restart, lets you remove the optional components and turn off automatic update checks, and fixes a few small display issues.

### Undervolting

- **Driver restarts** — When the graphics driver restarts, the card goes back to stock. Millivolt notices and applies your everyday profile again, if **Apply my everyday profile at sign-in** is on.
  - A profile applied with **Try until reboot** isn't applied again; Millivolt shows the card at stock.

### Updates

- **Remove components** — The **Updates** page has a **Remove** button for the PawnIO driver, the PawnIO modules and Intel PresentMon, and says what stops working before anything is removed.
  - Removing the PawnIO driver removes its modules too, and Millivolt asks for a restart when Windows needs one.
  - simple-nvidia-undervolt can't be removed, because Millivolt needs it.
  - `millivolt-cli components remove <component>` does the same from the command line.
- **Turn off automatic checks** — With **Install vetted updates automatically** off, Millivolt no longer checks GitHub on its own; it checks only when you choose **Check for updates**.

### Installer & Files

- **File details** — Every Millivolt program shows its product name, version and description in Windows, in the file's **Properties** and in Task Manager.
- **Removed components stay removed** — When you update Millivolt, the installer selects PresentMon only if it is still installed, so a PresentMon you removed doesn't come back.
- **Check your download** — Millivolt isn't code-signed, so Windows shows **Unknown publisher**. The release page shows the installer's SHA-256; compare it with `Get-FileHash` in PowerShell.

### Fixes

- **Centred labels** — Text on buttons, badges, chips and keyboard keys sits in the middle, including the number on the sidebar's **Updates** badge.
- **Show overlay** — The **In games**, **Always** and **Off** choices on the **Overlay** page fill their panel, with no empty space after **Off**.
- **Version labels** — Up-to-date components show one version, such as "Version 2.6.1", instead of "Installed 2.6.1.0 · vetted 2.6.1".
- **Command-line presets** — A preset applied with `millivolt-cli apply --preset` keeps its name, such as "Same speed, less heat · Balanced", instead of "CLI Profile (…)".

## v1.0.0 - 2026-12-11

The first public release of Millivolt: one-click undervolting for NVIDIA graphics cards, a benchmark and stress test to check your undervolt, an in-game overlay that never touches the game, and updates that install only versions Millivolt has checked.

### Highlights

- **One-click undervolting** — Choosing a goal and a strength for your card family applies a vetted undervolt curve that cuts power, heat and fan noise.
- **Injection-free overlay** — A lightweight in-game overlay shows FPS, frame times, a live frame time graph and GPU and CPU readings without injecting anything into the game.
- **Crash protection** — If an everyday profile keeps crashing, safe mode puts your card back to stock and pauses automatic tuning.
- **Profile benchmark** — A built-in benchmark compares your profiles with Stock, in your own games or with Millivolt's graphics load, and marks profiles that crash or misbehave as Unstable.
- **Stress test and track record** — A stress test runs one profile for up to an hour and stops at the first sign of trouble, and the **Tuning** page shows how many hours you have gamed with your everyday profile and what went wrong meanwhile.
- **Vetted updates** — The undervolt tool, sensor driver and frame-time service install and update only to versions Millivolt has checked and signed.

### Undervolting

- **Goals and strengths** — Profiles for GTX 10 through RTX 50 series cards come in three goals (**More speed**, **Same speed, less heat** and **Coolest and quietest**) and up to four strengths, from **Gentle** to **Max**.
- **Custom profiles** — Your own profiles set a voltage cap, the clock at that cap and a memory offset, and can be saved, edited and reused.
  - New profiles get their ID from the name, and saving a profile that is in use applies the new settings right away.
- **Try first, then every day** — **Try until reboot** applies a profile until Windows restarts, and **Use every day** applies it again each time you sign in.
  - **Wait before applying** gives you up to two minutes after sign-in to choose **Skip this time**, and holding `Shift` while Millivolt starts also skips it.
  - **Apply again after sleep** restores your everyday profile when the PC wakes up.
- **Favorites** — Up to three starred profiles sit in the sidebar and the tray menu, each with an optional keyboard shortcut.
- **Back to stock from anywhere** — The main window, the tray menu, **Reset GPU to Stock** in Millivolt's taskbar right-click menu (which works even while Millivolt is closed) and `millivolt-cli reset` all return the card to stock.
- **Confirmed settings** — Millivolt reads the curve back from the card after every change and tells you when it couldn't confirm the new settings.

### Crash Protection

- **Safe mode** — Two crashes or graphics driver resets within 24 hours of everyday use put the card back to stock and stop automatic tuning until you choose **Leave safe mode**.
  - Safe mode names the profile that caused it, shows in the main window and the tray, and can also be turned on by hand.
  - Profiles you are only trying until reboot never count toward safe mode.

### Benchmark

- **Compare profiles with Stock** — The **Benchmark** page measures up to seven profiles against Stock and shows the change in FPS, 1% lows, power, FPS per watt and temperature, so you can see which undervolt gives the best efficiency.
  - **In-game capture** measures a scene you play in your own game: Millivolt applies each profile, and the **Start or stop benchmark capture** shortcut (or **Start capture**) records it, with a REC chip in the overlay.
  - **Built-in workload** runs Millivolt's own two-phase graphics load without a window: peak boost with sudden load changes, then sustained heavy load.
  - Each profile runs one to five times, alternating with the others, and the results are averaged; the card warms up until its temperature settles before each measured run.
- **Screening, not a stability guarantee** — Results are labelled as an efficiency & screening benchmark. A crash, a graphics driver reset, wrong calculation results, a game crash or settings that don't stick mark a profile **Unstable**, and the benchmark moves on while keeping every finished result.
  - **Regression?** hints point out profiles that may be clock stretching or losing speed to a too-high memory offset.
  - Benchmark crashes never count toward safe mode.
- **Your settings come back** — Every profile is applied only while the benchmark runs. When it finishes, or when you choose **Abort** (also in the tray menu), your previous profile returns, unless the benchmark marked a profile with the same settings Unstable (then the card stays at stock). **Reset GPU to Stock** stops a running benchmark first, and a reset from the taskbar or the CLI during a run pauses the benchmark without undoing it.
- **Survives restarts** — A benchmark interrupted by closing Millivolt or restarting Windows puts your earlier settings back at the next start and waits on the **Benchmark** page with **Resume** and **Finish here**.
- **Results to keep** — Past results stay on the page with a frame time chart, **Set as everyday** turns the best stable profile into your everyday profile, and **Export JSON** and **Export CSV** save the numbers.
- **Quick capture** — Pressing the capture shortcut with no benchmark running records your current settings in the game you are playing.

### Stress Test

- **Stress test** — The **Stress test** page runs one profile for 10, 30 or 60 minutes under a mix of sustained full load, sudden load jumps, light load at the top boost clock, where undervolts often fail in menus and light games, and game-like load at medium clocks with a frame cap.
  - A graphics driver reset, a crashed or hung test, a wrong calculation result or settings that don't stick fail the test at once.
  - Each result shows how many checks passed, how steady the frame rate stayed and the clock, power and temperature minute by minute.
  - The test keeps running while the window is closed, the tray menu shows it with **Stop stress test**, and your previous settings come back when it ends.
  - A test interrupted by closing Millivolt or restarting Windows is closed at the next start: as failed if the card crashed or its driver reset, otherwise without a result.
  - Passing is a good sign, not a guarantee: the test catches profiles that fail quickly, and some undervolts fail only in certain games. Stress test crashes never count toward safe mode.
- **Failed settings stay off** — When a test fails, Millivolt doesn't put the failed settings back, even when they are your everyday profile; the card stays at stock.
  - While your everyday profile's newest test has failed, the **Tuning** and **Stress test** pages offer **Turn off everyday profile**.
- **Suggested for strong undervolts** — The **Tuning** page suggests a 30-minute test while your everyday profile is a Strong or Max preset that hasn't passed one.

### Track Record

- **Track record** — Under the status card, the **Tuning** page shows how long you have gamed with your everyday profile, the crashes and graphics driver resets seen meanwhile with the date of the last one, and the newest stress test of those settings.
  - Crashes and driver resets keep counting while Millivolt is closed, and the record starts over when you change the profile's settings.

### Overlay

- **Two layouts** — **Corner card** and **Top bar** (floating, or attached to the screen edge) switch with a keyboard shortcut, and each layout's groups can be shown, hidden and dragged into a new order.
- **Frame time graph** — The graph keeps single-frame spikes visible, and a lower update rate uses less GPU time.
- **Built to stay out of the way** — The overlay is designed to let borderless games keep Independent Flip, and the **Overlay** page warns you when it may be costing a game Independent Flip.
- **Display options** — Opacity, **OLED burn-in protection** (on by default), **Show it on my second screen** and **Hide from screen recordings** are all adjustable.
- **Game detection** — Games are found automatically, or you can track a specific game.

### Sensors

- **GPU and CPU readings** — Temperature, usage, clock, power, fan speed and video memory for the graphics card, and usage and clock for the processor.
  - Processor temperature and power come from the optional, signed PawnIO driver; without it they show as n/a.
  - FPS and frame times come from Intel PresentMon, which the installer sets up by default.
  - Readings a card doesn't report show as n/a, never as made-up numbers.

### App & Tray

- **Tray-first app** — Closing the window frees its memory while Millivolt keeps running in the tray, and **Open Millivolt when Windows starts** launches it at sign-in.
- **Keyboard shortcuts** — Shortcuts for the overlay, layouts, favorites and benchmark captures are recorded by pressing the keys you want.

### Updates & Installer

- **Components & Updates** — One page shows the installed and vetted versions of Millivolt, the undervolt tool, the PawnIO driver and its sensor modules, and Intel PresentMon.
  - **Install vetted updates automatically** (on by default) keeps the undervolt tool and sensor modules up to date and restores the previous version if a new one fails its check. A version you roll back from isn't installed again automatically.
  - Driver and PresentMon updates wait for you to click **Install**, and a new Millivolt version is one click (**Install now**) away.
- **Updates keep your undervolt** — Updating Millivolt keeps your current profile active instead of reapplying or dropping it.
- **Installer and uninstaller** — The installer sets up Millivolt and Intel PresentMon, with PawnIO as an optional extra, and the uninstaller returns the card to stock and asks up front whether to remove PawnIO, logs, settings and benchmark results.

### Known Limitations

- **Supported systems** — Windows 11 and Windows 10 22H2 (64-bit) with a desktop NVIDIA card supported by the undervolt tool; laptops with switchable graphics are best effort. Millivolt tunes the first NVIDIA card; PCs with several NVIDIA cards aren't supported yet.
- **Exclusive fullscreen** — Games running in true exclusive fullscreen don't show the overlay; use borderless fullscreen instead.
- **Graphics driver updates** — A driver update or reinstall returns the card to stock until your everyday profile is applied again at the next sign-in.
- **Anti-cheat** — Millivolt is designed to avoid known anti-cheat triggers: no injection, no hooks, no vulnerable drivers. Some anti-cheat systems may still react to any third-party kernel driver, including the optional PawnIO driver.

## v0.5.0 - 2026-12-10

Millivolt v0.5.0 adds the installer and vetted updates for every component Millivolt depends on. It is still a source-only pre-release: nothing is code-signed.

### Highlights

- **Installer and uninstaller** — One installer sets up Millivolt, its service and Intel PresentMon, with PawnIO as an optional extra.
- **Vetted updates** — The undervolt tool, the PawnIO driver and modules, Intel PresentMon and Millivolt itself update only to versions Millivolt has checked and signed.

### Updates

- **Components & Updates** — One page shows the installed and vetted versions of every component, with **Install**, **Rollback** and **Check for updates**.
  - **Install vetted updates automatically** (on by default) keeps the undervolt tool and sensor modules up to date and restores the previous version if a new one fails its check.
  - Driver and PresentMon updates wait for you to click **Install**, and a new Millivolt version is one click (**Install now**) away.
- **Signed component list** — The list of vetted versions is signed with post-quantum keys, a primary and an offline backup, and an older list is never accepted.
- **Checks without polling** — Updates are checked after start, sign-in and wake from sleep, at most once an hour, and whenever you ask.

### Installer

- **Install** — The installer sets up protected folders for the service, registers it to start with Windows, and adds a single **Millivolt** Start menu entry.
- **Uninstall** — The uninstaller returns the card to stock and asks up front whether to remove PawnIO, logs and settings.

### Undervolting

- **Reset GPU to Stock from the taskbar** — Right-clicking Millivolt on the taskbar offers **Reset GPU to Stock**, which works even while Millivolt is closed.
- **Updates keep your undervolt** — Updating or restarting the service keeps the current profile active instead of reapplying or dropping it.
- **Sign-in timing** — The service starts with Windows and still applies the everyday profile when a fast automatic sign-in beats it, but never again later in the same boot.

## v0.4.0 - 2026-12-10

Millivolt v0.4.0 adds the desktop app: undervolting, the overlay and settings in one window that lives in the tray. Source only: there is no installer yet, and nothing is code-signed.

### Highlights

- **Desktop app** — The **Tuning**, **Overlay** and **Settings** pages replace the command line for everyday use.
- **Tray-first** — Closing the window frees its memory while Millivolt keeps running in the tray with the overlay, shortcuts and undervolt controls.

### Undervolting

- **Goals and strengths** — Choosing a goal (**More speed**, **Same speed, less heat** or **Coolest and quietest**) and a strength picks a vetted preset for your card family.
- **Custom profiles** — Your own profiles set a voltage cap, the clock at that cap and a memory offset.
- **Try first, then every day** — **Try until restart** applies a profile until Windows restarts, and **Use every day** makes it your everyday profile.
- **Favorites** — Up to three starred profiles sit in the sidebar and the tray menu, each with an optional keyboard shortcut.

### Overlay

- **Overlay page** — A live preview of both layouts, with groups to show, hide and drag into a new order, and changes that reach the running overlay right away.
  - **Show it on my second screen**, OLED burn-in protection, opacity and **Hide from screen recordings** are all adjustable.
  - Games are found automatically, or you can track a specific game.
  - The page warns when the overlay may be costing a game Independent Flip.

### Settings

- **Startup** — **Open Millivolt when Windows starts**, the wait before the everyday profile is applied (with **Skip this time**), and **Apply again after sleep**.
- **Keyboard shortcuts** — Shortcuts for the overlay, layouts and favorites are recorded by pressing the keys you want.

### App & Tray

- **Window** — A dark window with live readings in the title bar and the Mica backdrop on Windows 11.
- **Loopback API** — A local, token-protected WebSocket API that only accepts connections from this PC, ready for the Stream Deck plugin.
- **Mock mode** — `millivolt.exe --mock` runs the whole app with animated test data and no service or graphics card.

## v0.3.0 - 2026-12-07

Millivolt v0.3.0 adds the in-game overlay. Source only: there is no installer yet, and nothing is code-signed.

### Highlights

- **Injection-free overlay** — A separate, click-through overlay window shows FPS, frame times, a live frame time graph and GPU and CPU readings without injecting anything into the game.

### Overlay

- **Two layouts** — **Corner card** and **Top bar** (a floating pill, or a compact bar attached to the screen edge), each with groups that can be shown, hidden and reordered.
- **Frame time graph** — The graph keeps single-frame spikes visible and updates at 60, 30, 15 or 4 Hz; a hidden overlay stops drawing entirely.
- **Built to stay out of the way** — The overlay is designed to let borderless games keep Independent Flip, and the present mode a game actually gets is reported with advice when it falls back.
- **Display options** — Opacity, OLED burn-in protection (on by default), an optional undervolt indicator, and an opt-in **Hide from screen recordings**.

### Command Line

- **`millivolt-cli overlay-test`** — Runs the overlay with live telemetry (or animated mock data) and keyboard shortcuts to show, hide and switch layouts.

## v0.2.0 - 2026-12-07

Millivolt v0.2.0 adds live sensor readings and frame-time capture. Source only: there is no installer yet, and nothing is code-signed.

### Highlights

- **Live telemetry** — `millivolt-cli telemetry` shows live GPU, CPU, memory and frame-rate readings without elevation.

### Sensors

- **GPU readings** — Temperature, usage, clock, power, fan speed (RPM and percent) and video memory come from NVIDIA's own driver library.
- **CPU readings** — Processor temperature and power come from the optional, signed PawnIO driver; without it, usage and clock come from Windows and temperature and power show as n/a.
  - PawnIO's sensor modules are hash-checked, and a modified module is refused.
- **Frame rate and frame times** — FPS, frame times and 1% lows come from Intel PresentMon for the game in the foreground, along with its graphics API.
- **No made-up numbers** — Readings a card or driver doesn't report show as n/a, never as zero.

## v0.1.0 - 2026-12-07

The first Millivolt pre-release: the hardware service that applies and resets NVIDIA undervolts, with a command-line tool to drive it. Source only: there is no installer yet, and nothing is code-signed.

### Highlights

- **Undervolting service** — A Windows service applies undervolt curves through the pinned, hash-checked [simple-nvidia-undervolt](https://github.com/vuplea/simple-nvidia-undervolt) tool and reads every change back from the card.
- **Crash protection** — Safe mode returns the card to stock when an everyday profile keeps crashing.
- **Command-line control** — `millivolt-cli` applies, checks and resets profiles without elevation.

### Undervolting

- **Vetted presets and custom curves** — Built-in presets for GTX 10 through RTX 50 series cards, or a custom voltage cap with the clock at that cap and a memory offset in MHz or percent.
- **Session and everyday profiles** — A profile applies until Windows restarts, or every day: the service applies an everyday profile again after sign-in (after a delay you can skip) and after sleep.
- **Read-back** — Every apply is checked against the curve the card actually reports, and a mismatch is reported instead of retried.
- **Back to stock** — `millivolt-cli reset` returns the card to stock and cancels a pending automatic apply.

### Crash Protection

- **Safe mode** — Two crashes or graphics driver resets within 24 hours of everyday use put the card back to stock and stop automatic tuning until safe mode is cleared.
  - Profiles applied only until restart never count toward safe mode.

### Command Line

- **`millivolt-cli`** — `status`, `service-state`, `apply`, `reset`, `capture-reference`, `safe-mode`, `auto-apply` and `presets` cover everything the service does.

### Security

- **Locked-down service** — Only the signed-in console user can send it requests, every request is typed and bounds-checked, and the service refuses to run the undervolt tool when its folder permissions or file hash are wrong.

# rmcord: answers of `/phoecord rmcord` and the progress lines of the script.
rmcord-warning = Warning: automating actions on a user account can break Discord's Terms of Service. Your account can be rate limited, suspended or banned, and deleted messages are gone for good. You use this at your own risk; the authors have no affiliation with Discord and accept no liability.
rmcord-help = **rmcord**: delete your own messages in bulk. Pick the control with `action`:
    `start` deletes in `channels` (ids, comma or space separated). Filters: `from` and `to` (YYYY-MM-DDTHH:MM in your local time, or YYYY-MM-DD), `types` (text, image, video, link, embed, sound, file, sticker; default all), `regex` with `mode` (`include` deletes matches, `exclude` deletes the rest).
    `schedule` takes the same options plus `at` and starts then. `cancel` drops the schedule.
    `pause`, `resume` and `stop` control the run; `status` shows the counts, channel and ETA; `log` shows the latest progress lines.
    Messages go one by one: a search page every 10 s, a delete every 0.6 s, slower after Discord rate limits.
rmcord-not-signed-in = Not signed in yet: wait for the gateway to connect, then try again.
rmcord-no-channels = Give at least one channel id in `channels`.
rmcord-already-running = A deletion is already running. Stop it first with `/phoecord rmcord stop`.
rmcord-started = Started deleting your messages in { $count } channel(s). Follow it with `/phoecord rmcord status`.
rmcord-schedule-failed = Could not set the timer: { $error }
rmcord-need-at = Give `at` (YYYY-MM-DDTHH:MM, your local time).
rmcord-schedule-past = That time is already past.
rmcord-scheduled = Scheduled for { $when }.
rmcord-schedule-cancelled = Schedule cancelled.
rmcord-nothing-scheduled = Nothing is scheduled.
rmcord-nothing-running = No deletion is running.
rmcord-paused = Paused.
rmcord-resumed = Resumed.
rmcord-stopped = Stopped.
rmcord-bad-date = Not a valid date: `{ $value }`. Use YYYY-MM-DDTHH:MM (your local time) or YYYY-MM-DD.
rmcord-bad-type = Unknown message type `{ $type }`. Types: text, image, video, link, embed, sound, file, sticker.
rmcord-bad-mode = Unknown mode `{ $mode }`. Use `include` or `exclude`.
rmcord-bad-action = Unknown action `{ $action }`. Use start, schedule, cancel, pause, resume, stop, status, log or help.
rmcord-bad-regex = `regex` does not compile here ({ $error }), so nothing was started and nothing was deleted. Look-around and back-references are not supported.
rmcord-empty-filter = The filter `{ $filter }` is empty, so nothing was started and nothing was deleted. Give it a value or leave it out.
rmcord-mode-alone = `mode` works only with `regex`, so nothing was started and nothing was deleted. Add a `regex` or leave `mode` out.
rmcord-sched-busy = The scheduled deletion was skipped: another one is still running.
rmcord-unknown = unknown
rmcord-status-idle = No deletion has run yet.
rmcord-state-running = running
rmcord-state-paused = paused
rmcord-state-stopped = stopped
rmcord-state-done = done
rmcord-status = rmcord is { $state }: deleted { $deleted } of { $total }, failed { $failed }. Search delay { $search } ms, delete delay { $delete } ms.
rmcord-status-channel = Channel: { $channel }
rmcord-status-eta = ETA for this channel: { $eta }
rmcord-status-scheduled = Scheduled for { $when } ({ $count } channel(s)).
rmcord-log-empty = No progress lines yet.
rmcord-log-searching = Searching { $label }...
rmcord-log-not-found = Channel { $id } not found, skipping.
rmcord-log-archived = Thread is archived and could not be opened again, skipping message.
rmcord-log-delete-limited = Rate limited, waiting { $wait }s. Delete delay raised to { $delay }ms.
rmcord-log-delete-retry = Delete failed ({ $status }), retrying... ({ $n }/{ $max })
rmcord-log-search-limited = Search rate limited, waiting { $wait }s. Search delay raised to { $delay }ms.
rmcord-log-not-indexed = Channel not indexed yet, waiting...
rmcord-log-search-error = Search error ({ $status }), skipping { $label }.
rmcord-log-index-updating = Search index updating ({ $total } results pending), waiting...
rmcord-log-no-more = No more messages in { $label }.
rmcord-log-skipped = Skipped { $count } filtered/non-deletable messages, next page...
rmcord-log-paused = Paused.
rmcord-log-resumed = Resumed.
rmcord-log-stopped = Stopped by user.
rmcord-log-done = All done!
rmcord-log-deleted = Deleted in { $channel } ({ $when }): { $content }
rmcord-log-failed = Not deleted in { $channel } ({ $when }), { $reason }: { $content }

# The channel menu entry and its windows
menu-rmcord-delete = Delete My Messages
rmcord-confirm = Delete all your messages in { $channel } (and in its threads)? This cannot be undone.
rmcord-window-delete = Delete
rmcord-window-cancel = Cancel
rmcord-window-stop = Stop
rmcord-window-close = Close
rmcord-no-window = The window could not be shown, so nothing was deleted.

# What a run left in place, and why (#541)
rmcord-log-gone = Already deleted (the search index lags), moving on.
rmcord-log-index-stuck = The search still lists { $total } message(s) in { $label } but returns none of them: giving up on it.
rmcord-log-threads = Looking for threads in { $label }...
rmcord-log-threads-found = { $count } thread(s) of { $label } to search.
rmcord-log-threads-error = Could not list archived threads of { $label } ({ $status }).
rmcord-log-unarchived = Opened archived thread { $id } again to delete in it.
rmcord-log-unarchive-failed = Could not open archived thread { $id } again (locked, or no right to).
rmcord-kept-system = { $count } notice(s) of the client's own (system messages cannot be deleted)
rmcord-kept-archived = { $count } in archived threads
rmcord-kept-no-access = { $count } where Discord refused (no access or no right)
rmcord-kept-failed = { $count } failed with error { $status }
rmcord-kept-no-answer = { $count } failed with no answer from Discord
rmcord-kept-unreachable = { $count } the search listed but never returned
rmcord-report = Deleted { $deleted } message(s) ({ $gone } were already gone).
rmcord-report-all = Nothing of yours was left.
rmcord-report-kept = Left { $count }: { $reasons }.
rmcord-report-filtered = { $count } skipped by your filters.

# The title bar's button (#541)
rmcord-title-button = 🗑 rmcord
rmcord-title-idle = Open a channel and click this button again to delete your messages there, or right-click a channel: Delete My Messages. `/phoecord rmcord` has the filters and the schedule.
rmcord-title-running = 🗑 rmcord: deleting (pause / stop)
rmcord-title-paused = 🗑 rmcord: paused (resume / stop)
menu-rmcord-running = Delete My Messages: pause / stop
rmcord-window-pause = Pause
rmcord-window-resume = Resume
rmcord-progress = Deleted { $deleted } of { $total }.

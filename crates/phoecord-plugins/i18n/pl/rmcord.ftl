# rmcord: answers of `/phoecord rmcord` and the progress lines of the script.
rmcord-warning = Ostrzeżenie: automatyzacja działań na koncie użytkownika może naruszać Warunki korzystania z Discorda. Twoje konto może zostać ograniczone, zawieszone lub zbanowane, a usunięte wiadomości znikają na zawsze. Używasz tego na własne ryzyko; autorzy nie są powiązani z Discordem i nie ponoszą odpowiedzialności.
rmcord-help = **rmcord**: hurtowo usuwa twoje własne wiadomości. Wybierz sterowanie przez `action`:
    `start` usuwa w `channels` (identyfikatory rozdzielone przecinkami lub spacjami). Filtry: `from` i `to` (YYYY-MM-DDTHH:MM w twoim czasie lokalnym lub YYYY-MM-DD), `types` (text, image, video, link, embed, sound, file, sticker; domyślnie wszystkie), `regex` z `mode` (`include` usuwa dopasowania, `exclude` usuwa resztę).
    `schedule` przyjmuje te same opcje oraz `at` i wtedy startuje. `cancel` anuluje harmonogram.
    `pause`, `resume` i `stop` sterują przebiegiem; `status` pokazuje liczby, kanał i szacowany czas; `log` pokazuje najnowsze wpisy postępu.
    Wiadomości są usuwane po kolei: strona wyszukiwania co 10 s, usunięcie co 0,6 s, wolniej po ograniczeniach tempa Discorda.
rmcord-not-signed-in = Jeszcze niezalogowano: poczekaj, aż brama się połączy, a potem spróbuj ponownie.
rmcord-no-channels = Podaj co najmniej jeden identyfikator kanału w `channels`.
rmcord-already-running = Usuwanie już trwa. Najpierw je zatrzymaj poleceniem `/phoecord rmcord stop`.
rmcord-started = Rozpoczęto usuwanie twoich wiadomości (kanały: { $count }). Śledź postęp poleceniem `/phoecord rmcord status`.
rmcord-schedule-failed = Nie udało się ustawić licznika czasu: { $error }
rmcord-need-at = Podaj `at` (YYYY-MM-DDTHH:MM, twój czas lokalny).
rmcord-schedule-past = Ta godzina już minęła.
rmcord-scheduled = Zaplanowano na { $when }.
rmcord-schedule-cancelled = Anulowano harmonogram.
rmcord-nothing-scheduled = Nic nie jest zaplanowane.
rmcord-nothing-running = Żadne usuwanie nie trwa.
rmcord-paused = Wstrzymano.
rmcord-resumed = Wznowiono.
rmcord-stopped = Zatrzymano.
rmcord-bad-date = Nieprawidłowa data: `{ $value }`. Użyj YYYY-MM-DDTHH:MM (twój czas lokalny) lub YYYY-MM-DD.
rmcord-bad-type = Nieznany typ wiadomości `{ $type }`. Typy: text, image, video, link, embed, sound, file, sticker.
rmcord-bad-mode = Nieznany tryb `{ $mode }`. Użyj `include` lub `exclude`.
rmcord-bad-action = Nieznana akcja `{ $action }`. Użyj start, schedule, cancel, pause, resume, stop, status, log lub help.
rmcord-bad-regex = `regex` nie kompiluje się tutaj ({ $error }), więc nic nie uruchomiono i nic nie usunięto. Wyrażenia lookaround i odwołania wsteczne nie są obsługiwane.
rmcord-empty-filter = Filtr `{ $filter }` jest pusty, więc nic nie uruchomiono i nic nie usunięto. Podaj wartość albo go pomiń.
rmcord-mode-alone = `mode` działa tylko z `regex`, więc nic nie uruchomiono i nic nie usunięto. Dodaj `regex` albo pomiń `mode`.
rmcord-sched-busy = Pominięto zaplanowane usuwanie: inne nadal trwa.
rmcord-unknown = nieznany
rmcord-status-idle = Żadne usuwanie jeszcze się nie odbyło.
rmcord-state-running = w toku
rmcord-state-paused = wstrzymane
rmcord-state-stopped = zatrzymane
rmcord-state-done = zakończone
rmcord-status = rmcord: { $state }: usunięto { $deleted } z { $total }, niepowodzenia: { $failed }. Opóźnienie wyszukiwania { $search } ms, opóźnienie usuwania { $delete } ms.
rmcord-status-channel = Kanał: { $channel }
rmcord-status-eta = Szacowany czas dla tego kanału: { $eta }
rmcord-status-scheduled = Zaplanowano na { $when } (kanały: { $count }).
rmcord-log-empty = Brak wpisów postępu.
rmcord-log-searching = Przeszukiwanie { $label }...
rmcord-log-not-found = Nie znaleziono kanału { $id }, pomijanie.
rmcord-log-archived = Wątek jest zarchiwizowany i nie udało się go ponownie otworzyć, pomijanie wiadomości.
rmcord-log-delete-limited = Ograniczenie tempa, oczekiwanie { $wait } s. Opóźnienie usuwania zwiększono do { $delay } ms.
rmcord-log-delete-retry = Usuwanie nie powiodło się ({ $status }), ponawianie... ({ $n }/{ $max })
rmcord-log-search-limited = Ograniczenie tempa wyszukiwania, oczekiwanie { $wait } s. Opóźnienie wyszukiwania zwiększono do { $delay } ms.
rmcord-log-not-indexed = Kanał nie jest jeszcze zaindeksowany, oczekiwanie...
rmcord-log-search-error = Błąd wyszukiwania ({ $status }), pomijanie { $label }.
rmcord-log-index-updating = Indeks wyszukiwania się aktualizuje (oczekujące wyniki: { $total }), oczekiwanie...
rmcord-log-no-more = Nie ma więcej wiadomości w { $label }.
rmcord-log-skipped = Pominięto odfiltrowane/nieusuwalne wiadomości: { $count }, następna strona...
rmcord-log-paused = Wstrzymano.
rmcord-log-resumed = Wznowiono.
rmcord-log-stopped = Zatrzymane przez użytkownika.
rmcord-log-done = Wszystko gotowe!
rmcord-log-deleted = Usunięto w { $channel } ({ $when }): { $content }
rmcord-log-failed = Nie usunięto w { $channel } ({ $when }), { $reason }: { $content }

# The channel menu entry and its windows
menu-rmcord-delete = Usuń moje wiadomości
rmcord-confirm = Usunąć wszystkie twoje wiadomości w { $channel } (i w jego wątkach)? Tego nie da się cofnąć.
rmcord-window-delete = Usuń
rmcord-window-cancel = Anuluj
rmcord-window-stop = Zatrzymaj
rmcord-window-close = Zamknij
rmcord-no-window = Nie udało się pokazać okna, więc nic nie zostało usunięte.

# What a run left in place, and why (#541)
rmcord-log-gone = Już usunięta (indeks wyszukiwania jest opóźniony), dalej.
rmcord-log-index-stuck = Wyszukiwanie nadal podaje wiadomości w { $label } ({ $total }), ale nie zwraca żadnej z nich: rezygnacja.
rmcord-log-threads = Szukanie wątków w { $label }...
rmcord-log-threads-found = Wątki w { $label } do przeszukania: { $count }.
rmcord-log-threads-error = Nie udało się wypisać zarchiwizowanych wątków { $label } ({ $status }).
rmcord-log-unarchived = Ponownie otwarto zarchiwizowany wątek { $id }, aby w nim usuwać.
rmcord-log-unarchive-failed = Nie udało się ponownie otworzyć zarchiwizowanego wątku { $id } (zablokowany lub brak uprawnień).
rmcord-kept-system = komunikaty samego klienta: { $count } (wiadomości systemowych nie można usuwać)
rmcord-kept-archived = w zarchiwizowanych wątkach: { $count }
rmcord-kept-no-access = tam, gdzie Discord odmówił (brak dostępu lub uprawnień): { $count }
rmcord-kept-failed = nieudane z błędem { $status }: { $count }
rmcord-kept-no-answer = nieudane bez odpowiedzi Discorda: { $count }
rmcord-kept-unreachable = podane przez wyszukiwanie, ale nigdy niezwrócone: { $count }
rmcord-report = Usunięte wiadomości: { $deleted } (już wcześniej usunięte: { $gone }).
rmcord-report-all = Nie zostało nic twojego.
rmcord-report-kept = Pozostawiono { $count }: { $reasons }.
rmcord-report-filtered = Pominięte przez twoje filtry: { $count }.

# The title bar's button (#541)
rmcord-title-button = 🗑 rmcord
rmcord-title-idle = Otwórz kanał i kliknij ten przycisk ponownie, aby usunąć tam swoje wiadomości, albo kliknij kanał prawym przyciskiem: Usuń moje wiadomości. `/phoecord rmcord` ma filtry i harmonogram.
rmcord-title-running = 🗑 rmcord: usuwanie (wstrzymaj / zatrzymaj)
rmcord-title-paused = 🗑 rmcord: wstrzymane (wznów / zatrzymaj)
menu-rmcord-running = Usuń moje wiadomości: wstrzymaj / zatrzymaj
rmcord-window-pause = Wstrzymaj
rmcord-window-resume = Wznów
rmcord-progress = Usunięto { $deleted } z { $total }.

# rmcord: ответы `/phoecord rmcord` и строки прогресса скрипта.
rmcord-warning = Предупреждение: автоматизация действий на пользовательском аккаунте может нарушать Условия использования Discord. Аккаунт могут ограничить по частоте, заблокировать или забанить, а удалённые сообщения не вернуть. Вы используете это на свой риск; авторы не связаны с Discord и не несут ответственности.
rmcord-help = **rmcord**: массовое удаление своих сообщений. Действие выбирается в `action`:
    `start` удаляет в каналах из `channels` (id через запятую или пробел). Фильтры: `from` и `to` (ГГГГ-ММ-ДДTЧЧ:ММ по вашему местному времени или ГГГГ-ММ-ДД), `types` (text, image, video, link, embed, sound, file, sticker; по умолчанию все), `regex` с `mode` (`include` удаляет совпавшие, `exclude` удаляет остальные).
    `schedule` принимает те же параметры плюс `at` и стартует в это время. `cancel` отменяет расписание.
    `pause`, `resume` и `stop` управляют запуском; `status` показывает счётчики, канал и оставшееся время; `log` показывает последние строки прогресса.
    Сообщения удаляются по одному: страница поиска раз в 10 с, удаление раз в 0,6 с, медленнее после лимитов Discord.
rmcord-not-signed-in = Вход ещё не выполнен: дождитесь подключения к шлюзу и повторите.
rmcord-no-channels = Укажите хотя бы один id канала в `channels`.
rmcord-already-running = Удаление уже идёт. Сначала остановите его: `/phoecord rmcord stop`.
rmcord-started = Удаление ваших сообщений начато в каналах: { $count }. Следите: `/phoecord rmcord status`.
rmcord-schedule-failed = Не удалось поставить таймер: { $error }
rmcord-need-at = Укажите `at` (ГГГГ-ММ-ДДTЧЧ:ММ, местное время).
rmcord-schedule-past = Это время уже прошло.
rmcord-scheduled = Запланировано на { $when }.
rmcord-schedule-cancelled = Расписание отменено.
rmcord-nothing-scheduled = Ничего не запланировано.
rmcord-nothing-running = Удаление не идёт.
rmcord-paused = Пауза.
rmcord-resumed = Продолжаю.
rmcord-stopped = Остановлено.
rmcord-bad-date = Неверная дата: `{ $value }`. Формат ГГГГ-ММ-ДДTЧЧ:ММ (местное время) или ГГГГ-ММ-ДД.
rmcord-bad-type = Неизвестный тип сообщения `{ $type }`. Типы: text, image, video, link, embed, sound, file, sticker.
rmcord-bad-mode = Неизвестный режим `{ $mode }`. Используйте `include` или `exclude`.
rmcord-bad-action = Неизвестное действие `{ $action }`. Доступно: start, schedule, cancel, pause, resume, stop, status, log, help.
rmcord-bad-regex = `regex` здесь не компилируется ({ $error }), поэтому ничего не запущено и ничего не удалено. Просмотр вперёд и назад и обратные ссылки не поддерживаются.
rmcord-empty-filter = Фильтр `{ $filter }` пуст, поэтому ничего не запущено и ничего не удалено. Укажите значение или уберите его.
rmcord-mode-alone = `mode` работает только вместе с `regex`, поэтому ничего не запущено и ничего не удалено. Добавьте `regex` или уберите `mode`.
rmcord-sched-busy = Запланированное удаление пропущено: предыдущее ещё идёт.
rmcord-unknown = неизвестно
rmcord-status-idle = Удаление ещё не запускалось.
rmcord-state-running = идёт
rmcord-state-paused = на паузе
rmcord-state-stopped = остановлено
rmcord-state-done = завершено
rmcord-status = rmcord: { $state }; удалено { $deleted } из { $total }, ошибок { $failed }. Задержка поиска { $search } мс, задержка удаления { $delete } мс.
rmcord-status-channel = Канал: { $channel }
rmcord-status-eta = Осталось по этому каналу: { $eta }
rmcord-status-scheduled = Запланировано на { $when } (каналов: { $count }).
rmcord-log-empty = Строк прогресса пока нет.
rmcord-log-searching = Поиск в { $label }...
rmcord-log-not-found = Канал { $id } не найден, пропускаю.
rmcord-log-archived = Ветка в архиве и не открылась заново, сообщение пропущено.
rmcord-log-delete-limited = Лимит запросов, жду { $wait } с. Задержка удаления поднята до { $delay } мс.
rmcord-log-delete-retry = Не удалось удалить ({ $status }), повторяю... ({ $n }/{ $max })
rmcord-log-search-limited = Лимит запросов поиска, жду { $wait } с. Задержка поиска поднята до { $delay } мс.
rmcord-log-not-indexed = Канал ещё не проиндексирован, жду...
rmcord-log-search-error = Ошибка поиска ({ $status }), пропускаю { $label }.
rmcord-log-index-updating = Индекс поиска обновляется (ожидает результатов: { $total }), жду...
rmcord-log-no-more = В { $label } больше нет сообщений.
rmcord-log-skipped = Пропущено сообщений, не подошедших под фильтры или не удаляемых: { $count }, следующая страница...
rmcord-log-paused = Пауза.
rmcord-log-resumed = Продолжаю.
rmcord-log-stopped = Остановлено пользователем.
rmcord-log-done = Готово!
rmcord-log-deleted = Удалено в { $channel } ({ $when }): { $content }
rmcord-log-failed = Не удалено в { $channel } ({ $when }), { $reason }: { $content }

# Пункт меню канала и его окна
menu-rmcord-delete = Удалить мои сообщения
rmcord-confirm = Удалить все ваши сообщения в { $channel } (и в его ветках)? Отменить это нельзя.
rmcord-window-delete = Удалить
rmcord-window-cancel = Отмена
rmcord-window-stop = Остановить
rmcord-window-close = Закрыть
rmcord-no-window = Окно показать не удалось, поэтому ничего не удалено.

# Что запуск оставил и почему (#541)
rmcord-log-gone = Уже удалено (индекс поиска отстаёт), дальше.
rmcord-log-index-stuck = Поиск всё ещё числит { $total } сообщ. в { $label }, но не отдаёт ни одного: пропускаю канал.
rmcord-log-threads = Ищу ветки в { $label }...
rmcord-log-threads-found = Веток в { $label } для поиска: { $count }.
rmcord-log-threads-error = Не удалось получить архивные ветки { $label } ({ $status }).
rmcord-log-unarchived = Архивная ветка { $id } открыта заново, чтобы удалить в ней.
rmcord-log-unarchive-failed = Не удалось открыть архивную ветку { $id } (закрыта или нет прав).
rmcord-kept-system = { $count } служебных сообщ. клиента (их нельзя удалить)
rmcord-kept-archived = { $count } в архивных ветках
rmcord-kept-no-access = { $count }: Discord отказал (нет доступа или прав)
rmcord-kept-failed = { $count } с ошибкой { $status }
rmcord-kept-no-answer = { $count } без ответа от Discord
rmcord-kept-unreachable = { $count }: поиск их числит, но не отдаёт
rmcord-report = Удалено сообщений: { $deleted } (уже удалены были: { $gone }).
rmcord-report-all = Ничего вашего не осталось.
rmcord-report-kept = Осталось { $count }: { $reasons }.
rmcord-report-filtered = Пропущено фильтрами: { $count }.

# The title bar's button (#541)
rmcord-title-button = 🗑 rmcord
rmcord-title-idle = Откройте канал и нажмите эту кнопку снова, чтобы удалить там свои сообщения, или нажмите правой кнопкой на канал: «Удалить мои сообщения». Фильтры и расписание в `/phoecord rmcord`.
rmcord-title-running = 🗑 rmcord: удаляю (пауза / стоп)
rmcord-title-paused = 🗑 rmcord: пауза (продолжить / стоп)
menu-rmcord-running = Удалить мои сообщения: пауза / стоп
rmcord-window-pause = Пауза
rmcord-window-resume = Продолжить
rmcord-progress = Удалено { $deleted } из { $total }.

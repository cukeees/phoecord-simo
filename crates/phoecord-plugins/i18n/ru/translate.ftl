# Translate: ответы `/phoecord translate` и `/phoecord autotranslate`.
translate-result = { $text }
    -# Переведено с языка: { $language }
translate-auto-on = Автоперевод **включён**: ваши сообщения переводятся перед отправкой.
translate-auto-off = Автоперевод **выключен**.
translate-auto-failed-title = Сообщение не переведено
translate-bad-language = Неизвестный язык `{ $language }`. Укажите код вроде `de` или название вроде `German`.
translate-bad-message = Это не id или ссылка на сообщение, либо непонятно, в каком канале искать.
translate-no-text = В этом сообщении нет текста для перевода.
translate-busy = Это сообщение уже переводится.
translate-need-text = Укажите `text` или `message`.
translate-failed = Не удалось перевести: { $error }
menu-auto-translate = Автоперевод моих сообщений
menu-translate = Перевести сообщение
menu-dismiss-translation = Скрыть перевод
window-channel = Язык перевода в этом канале
window-guild = Язык перевода на этом сервере
window-scope-hint = Приоритет языка для сообщений — канал, затем сервер, затем общие настройки. Введите - для сброса отдельного языка.

# Settings tab labels (2.4.2)
setting-sent-input = Язык ваших сообщений
setting-sent-output = Переводить ваши сообщения на
setting-received-input = Язык входящих сообщений
setting-received-output = Переводить входящие на

# The window (2.4.10)
menu-translate-window = Настройки перевода
window-title = Перевод
window-auto-on = Автоперевод включён: ваши сообщения переводятся перед отправкой.
window-auto-off = Автоперевод выключен.
window-hint = Введите код или английское название языка. Для исходного языка доступно auto, для целевого — interface (язык Discord). Дефис возвращает язык по умолчанию. В настройках плагина те же языки. Пустое поле оставляет значение без изменений.
language-interface = Язык интерфейса Discord
window-save = Сохранить
window-close = Закрыть
window-not-here = Окну перевода нужен PhoeCord внутри Phoenix; используйте вкладку настроек или /phoecord translate.
setting-replace-text = Заменять текст сообщения переводом, когда это безопасно; правка своего сообщения тогда начнётся с перевода
setting-quick-translate = Кнопка перевода при наведении

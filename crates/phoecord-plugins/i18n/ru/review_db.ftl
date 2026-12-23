# ReviewDB: ответ `/phoecord reviews`.
review_db-header = **Отзывы о { $user }: { $count }**
review_db-line = { $who }{ $when }: { $text }
review_db-notice = -# { $text }
review_db-none = Отзывов пока нет.
review_db-next = Дальше: `/phoecord reviews user:{ $user } page:{ $page }`
review_db-cut = (обрезано до 2000 символов, предела Discord)
review_db-opted-out = Этот пользователь отказался от ReviewDB.
review_db-too-fast = Слишком частые запросы. Подождите несколько секунд и попробуйте снова.
review_db-failed = Не удалось загрузить отзывы. Попробуйте позже.
review_db-bad-user = Это не id и не упоминание пользователя.
review_db-bad-page = `page` должно быть числом от 1.

# Settings tab labels (2.4.2)
setting-show-warning = Показывать уведомления ReviewDB
setting-hide-blocked-users = Скрывать отзывы заблокированных
setting-hide-timestamps = Скрывать время
review_db-menu = Посмотреть отзывы
review_db-close = Закрыть
review_db-more = Ещё { $count }: /phoecord reviews user:{ $user }

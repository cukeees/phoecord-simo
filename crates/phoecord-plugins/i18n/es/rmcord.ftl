# rmcord: answers of `/phoecord rmcord` and the progress lines of the script.
rmcord-warning = Aviso: automatizar acciones en una cuenta de usuario puede infringir los Términos de servicio de Discord. Tu cuenta puede sufrir limitaciones de velocidad, suspensión o baneo, y los mensajes eliminados se pierden para siempre. Lo usas bajo tu propio riesgo; los autores no tienen afiliación con Discord y no aceptan ninguna responsabilidad.
rmcord-help = **rmcord**: elimina tus propios mensajes en bloque. Elige el control con `action`:
    `start` elimina en `channels` (ids, separados por comas o espacios). Filtros: `from` y `to` (YYYY-MM-DDTHH:MM en tu hora local, o YYYY-MM-DD), `types` (text, image, video, link, embed, sound, file, sticker; por defecto todos), `regex` con `mode` (`include` elimina las coincidencias, `exclude` elimina el resto).
    `schedule` acepta las mismas opciones más `at` y empieza entonces. `cancel` descarta la programación.
    `pause`, `resume` y `stop` controlan la ejecución; `status` muestra los recuentos, el canal y el tiempo estimado; `log` muestra las últimas líneas de progreso.
    Los mensajes van uno a uno: una página de búsqueda cada 10 s, una eliminación cada 0.6 s, más lento tras los límites de velocidad de Discord.
rmcord-not-signed-in = Aún no has iniciado sesión: espera a que se conecte el gateway y vuelve a intentarlo.
rmcord-no-channels = Indica al menos un id de canal en `channels`.
rmcord-already-running = Ya hay una eliminación en marcha. Detenla primero con `/phoecord rmcord stop`.
rmcord-started = Iniciada la eliminación de tus mensajes en { $count } canal(es). Síguela con `/phoecord rmcord status`.
rmcord-schedule-failed = No se pudo establecer el temporizador: { $error }
rmcord-need-at = Indica `at` (YYYY-MM-DDTHH:MM, tu hora local).
rmcord-schedule-past = Esa hora ya ha pasado.
rmcord-scheduled = Programada para { $when }.
rmcord-schedule-cancelled = Programación cancelada.
rmcord-nothing-scheduled = No hay nada programado.
rmcord-nothing-running = No hay ninguna eliminación en marcha.
rmcord-paused = En pausa.
rmcord-resumed = Reanudada.
rmcord-stopped = Detenida.
rmcord-bad-date = Fecha no válida: `{ $value }`. Usa YYYY-MM-DDTHH:MM (tu hora local) o YYYY-MM-DD.
rmcord-bad-type = Tipo de mensaje desconocido `{ $type }`. Tipos: text, image, video, link, embed, sound, file, sticker.
rmcord-bad-mode = Modo desconocido `{ $mode }`. Usa `include` o `exclude`.
rmcord-bad-action = Acción desconocida `{ $action }`. Usa start, schedule, cancel, pause, resume, stop, status, log o help.
rmcord-bad-regex = `regex` no se puede compilar aquí ({ $error }), así que no se ha iniciado ni eliminado nada. No se admiten lookaround ni referencias inversas.
rmcord-empty-filter = El filtro `{ $filter }` está vacío, así que no se ha iniciado ni eliminado nada. Dale un valor u omítelo.
rmcord-mode-alone = `mode` solo funciona con `regex`, así que no se ha iniciado ni eliminado nada. Añade un `regex` u omite `mode`.
rmcord-sched-busy = La eliminación programada se omitió: todavía hay otra en marcha.
rmcord-unknown = desconocido
rmcord-status-idle = Aún no se ha ejecutado ninguna eliminación.
rmcord-state-running = en marcha
rmcord-state-paused = en pausa
rmcord-state-stopped = detenida
rmcord-state-done = terminada
rmcord-status = rmcord está { $state }: eliminados { $deleted } de { $total }, fallidos { $failed }. Retardo de búsqueda { $search } ms, retardo de eliminación { $delete } ms.
rmcord-status-channel = Canal: { $channel }
rmcord-status-eta = Tiempo estimado para este canal: { $eta }
rmcord-status-scheduled = Programada para { $when } ({ $count } canal(es)).
rmcord-log-empty = Aún no hay líneas de progreso.
rmcord-log-searching = Buscando { $label }...
rmcord-log-not-found = Canal { $id } no encontrado, se omite.
rmcord-log-archived = El hilo está archivado y no se pudo volver a abrir; se omite el mensaje.
rmcord-log-delete-limited = Límite de velocidad alcanzado, esperando { $wait }s. Retardo de eliminación subido a { $delay } ms.
rmcord-log-delete-retry = Falló la eliminación ({ $status }), reintentando... ({ $n }/{ $max })
rmcord-log-search-limited = Límite de velocidad de búsqueda alcanzado, esperando { $wait }s. Retardo de búsqueda subido a { $delay } ms.
rmcord-log-not-indexed = El canal aún no está indexado, esperando...
rmcord-log-search-error = Error de búsqueda ({ $status }), se omite { $label }.
rmcord-log-index-updating = Índice de búsqueda actualizándose ({ $total } resultados pendientes), esperando...
rmcord-log-no-more = No hay más mensajes en { $label }.
rmcord-log-skipped = Omitidos { $count } mensajes filtrados/no eliminables, siguiente página...
rmcord-log-paused = En pausa.
rmcord-log-resumed = Reanudada.
rmcord-log-stopped = Detenida por el usuario.
rmcord-log-done = ¡Todo hecho!
rmcord-log-deleted = Eliminado en { $channel } ({ $when }): { $content }
rmcord-log-failed = No eliminado en { $channel } ({ $when }), { $reason }: { $content }

# The channel menu entry and its windows
menu-rmcord-delete = Eliminar mis mensajes
rmcord-confirm = ¿Eliminar todos tus mensajes en { $channel } (y en sus hilos)? Esto no se puede deshacer.
rmcord-window-delete = Eliminar
rmcord-window-cancel = Cancelar
rmcord-window-stop = Detener
rmcord-window-close = Cerrar
rmcord-no-window = No se pudo mostrar la ventana, así que no se eliminó nada.

# What a run left in place, and why (#541)
rmcord-log-gone = Ya estaba eliminado (el índice de búsqueda va con retraso); seguimos.
rmcord-log-index-stuck = La búsqueda sigue listando { $total } mensaje(s) en { $label } pero no devuelve ninguno: se abandona.
rmcord-log-threads = Buscando hilos en { $label }...
rmcord-log-threads-found = { $count } hilo(s) de { $label } que buscar.
rmcord-log-threads-error = No se pudieron listar los hilos archivados de { $label } ({ $status }).
rmcord-log-unarchived = Hilo archivado { $id } abierto de nuevo para eliminar en él.
rmcord-log-unarchive-failed = No se pudo volver a abrir el hilo archivado { $id } (bloqueado o sin permiso).
rmcord-kept-system = { $count } aviso(s) del propio cliente (los mensajes de sistema no se pueden eliminar)
rmcord-kept-archived = { $count } en hilos archivados
rmcord-kept-no-access = { $count } donde Discord se negó (sin acceso o sin permiso)
rmcord-kept-failed = { $count } fallaron con error { $status }
rmcord-kept-no-answer = { $count } fallaron sin respuesta de Discord
rmcord-kept-unreachable = { $count } que la búsqueda listó pero nunca devolvió
rmcord-report = { $deleted } mensaje(s) eliminado(s) ({ $gone } ya no estaban).
rmcord-report-all = No quedó nada tuyo.
rmcord-report-kept = Quedaron { $count }: { $reasons }.
rmcord-report-filtered = { $count } omitidos por tus filtros.

# The title bar's button (#541)
rmcord-title-button = 🗑 rmcord
rmcord-title-idle = Abre un canal y haz clic de nuevo en este botón para eliminar tus mensajes allí, o haz clic derecho en un canal: Eliminar mis mensajes. `/phoecord rmcord` tiene los filtros y la programación.
rmcord-title-running = 🗑 rmcord: eliminando (pausar / detener)
rmcord-title-paused = 🗑 rmcord: en pausa (reanudar / detener)
menu-rmcord-running = Eliminar mis mensajes: pausar / detener
rmcord-window-pause = Pausar
rmcord-window-resume = Reanudar
rmcord-progress = Eliminados { $deleted } de { $total }.

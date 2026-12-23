# The /phoecord command. Every `/phoecord <name>` answer is rendered while this plugin runs, so
# the answers of other plugins' subcommands live here too, with the plugin id as key prefix.
plugins-header = Plugins de PhoeCord
plugin-off = El plugin `{ $id }` está desactivado. Actívalo con `/phoecord toggle { $id }`.
unknown-command = Comando desconocido `{ $name }`.
toggle-unknown = No hay ningún plugin llamado `{ $id }`. Prueba `/phoecord plugins`.
toggle-self = `{ $id }` no puede desactivarse a sí mismo aquí; usa `phoecord disable { $id }`.
toggle-on = `{ $id }` ya está activado.
toggle-off = `{ $id }` ya está desactivado.
toggle-reconnect = Surte efecto cuando Discord se vuelve a conectar (Ctrl+R).
toggle-failed = No se pudo cambiar `{ $id }`: { $error }
owned-no-reply = El comando `/phoecord { $name }` no se ejecutó. ¿Está activado el plugin? Actívalo con `/phoecord toggle { $id }`.
# fake_deafen
fake_deafen-on = El ensordecimiento falso está **activado**: los demás te ven silenciado y ensordecido.
fake_deafen-off = El ensordecimiento falso está **desactivado**.
fake_deafen-unknown-state = Estado desconocido `{ $state }`. Usa `on` u `off`.
# follow_user
follow_user-following = Siguiendo al usuario `{ $id }`.
follow_user-trigger = Uniéndose al canal del usuario seguido.
follow_user-unfollowed = Ya no sigues a nadie.
follow_user-bad-user = `{ $user }` no es un id ni una mención de usuario.

# AntiRickroll: `/phoecord rickrolls`.
anti_rickroll-none = Todavía no se han visto enlaces de rickroll.
anti_rickroll-header = Mensajes con enlaces de rickroll: { $count }
anti_rickroll-line-known = { $channel } mensaje { $message }: `{ $url }` es un rickroll conocido.
anti_rickroll-line-custom = { $channel } mensaje { $message }: `{ $url }` coincide con uno de tus filtros de rickrolls.

# VoiceChatUtilities: `/phoecord vcu`.
voice_chat_utilities-started = Iniciada la acción { $action } para { $count } miembro(s) de <#{ $channel }>.
voice_chat_utilities-stopped = Detenidas { $count } tarea(s) en curso.
voice_chat_utilities-idle = No hay ninguna acción en curso en el canal de voz.
voice_chat_utilities-status-line = { $action } en <#{ $channel }>: { $done } de { $count } hechos.
voice_chat_utilities-bad-action = Acción desconocida `{ $action }`. Usa disconnect, mute, unmute, deafen, undeafen, move, stop o status.
voice_chat_utilities-need-channel = Indica el canal de voz como id o mención.
voice_chat_utilities-unknown-channel = El canal `{ $channel }` es desconocido.
voice_chat_utilities-not-voice = <#{ $channel }> no es un canal de voz ni de escenario.
voice_chat_utilities-need-target = Mover necesita un canal de voz de destino.
voice_chat_utilities-bad-target = `{ $channel }` no es otro canal de voz del mismo servidor.
voice_chat_utilities-empty = No hay nadie en <#{ $channel }>.
voice_chat_utilities-nobody = No hay nadie más que tú en <#{ $channel }>.

# rmcord: the command ran without the plugin handling the interaction (shown by the command plugin).
rmcord-no-reply = El comando rmcord no se ejecutó. ¿Está activado el plugin? Actívalo con `/phoecord toggle rmcord`.

# SilentDelete: the command ran without the plugin handling the interaction (shown by the command plugin).
silent_delete-no-reply = El comando SilentDelete no se ejecutó. ¿Está activado el plugin? Actívalo con `/phoecord toggle silent_delete`.
voice_chat_utilities-no-reply = No hay nada que mostrar: ejecútalo como `/phoecord vcu`.
# QuestMaster: `/phoecord quests`.
quest_master-opening = Abriendo la ventana de QuestMaster.
quest_master-starting = QuestMaster se está iniciando; el progreso va al registro de PhoeCord.
quest_master-already = QuestMaster ya está en marcha. `/phoecord quests status` lo muestra; `/phoecord quests retry` lo reinicia.
quest_master-stopping = QuestMaster se está deteniendo.
quest_master-not-running = QuestMaster no está en marcha.
quest_master-retry = QuestMaster se reinicia en un momento; luego elige misiones con `/phoecord quests start`.
quest_master-claiming = Reclamando la recompensa de `{ $id }`; el resultado va al registro.
quest_master-claim-none = `{ $id }` no tiene ninguna recompensa que reclamar.
quest_master-claim-missing = Indica la misión: `/phoecord quests claim <quest id>`.
quest_master-unknown-action = Acción desconocida `{ $action }`. Usa open, list, start, stop, status, claim o retry.
quest_master-list-empty = Aún no se han cargado misiones; cargándolas ahora. Vuelve a ejecutar el comando en un momento.
quest_master-list-header = Misiones: { $count }
quest_master-list-line = `{ $id }` { $name }: { $type }, { $label }: { $reward }
quest_master-status-header = QuestMaster: { $phase }, bucle #{ $loop }
quest_master-status-empty = Aún no hay tareas.
quest_master-status-line = `{ $id }` { $name }: { $type }, { $state }, { $cur }/{ $max }
quest_master-phase-idle = detenido
quest_master-phase-loading = cargando misiones
quest_master-phase-picker = esperando `/phoecord quests start`
quest_master-phase-running = en marcha
quest_master-phase-finished = ciclo terminado
quest_master-st-queue = en cola
quest_master-st-pending = pendiente
quest_master-st-running = en marcha
quest_master-st-completed = completada
quest_master-st-claimed = reclamada
quest_master-st-failed = abortada
quest_master-st-enroll = acción necesaria: acepta la misión en Discord
quest_master-st-claimable = completada, reclama con `/phoecord quests claim { $id }`
quest_master-st-claim-waiting = reclamando...
quest_master-st-claim-failed = acción necesaria: busca un captcha en Discord
quest_master-consent-none = No hay ninguna autorización esperando respuesta.
quest_master-consent-other = La autorización pendiente es para la app `{ $id }`.
quest_master-consent-yes = Autorizando la app `{ $id }` para la misión de logro.
quest_master-consent-no = No se autoriza la app `{ $id }`.

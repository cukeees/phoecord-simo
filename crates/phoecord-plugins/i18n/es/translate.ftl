# Translate: answers of `/phoecord translate` and `/phoecord autotranslate`.
translate-result = { $text }
    -# Traducido de { $language }
translate-auto-on = La traducción automática está **activada**: tus mensajes se traducen antes de enviarse.
translate-auto-off = La traducción automática está **desactivada**.
translate-auto-failed-title = Mensaje no traducido
translate-bad-language = Idioma desconocido `{ $language }`. Usa un código como `de` o un nombre como `German`.
translate-bad-message = No es un id ni un enlace de mensaje, o no hay ningún canal donde buscar.
translate-no-text = Ese mensaje no tiene texto que traducir.
translate-busy = Ese mensaje ya se está traduciendo.
translate-need-text = Indica `text` o `message`.
translate-failed = No se pudo traducir: { $error }
menu-auto-translate = Traducir automáticamente mis mensajes
menu-translate = Traducir mensaje
menu-dismiss-translation = Ocultar traducción
window-channel = Idioma de destino de este canal
window-guild = Idioma de destino de este servidor
window-scope-hint = Se prioriza el canal, después el servidor y luego los ajustes globales. Escribe - para restablecer un idioma.

# Settings tab labels (2.4.2)
setting-sent-input = Idioma de tus mensajes
setting-sent-output = Traducir tus mensajes a
setting-received-input = Idioma de los mensajes recibidos
setting-received-output = Traducir los mensajes recibidos a

# The window (2.4.10)
menu-translate-window = Ajustes de traducción
window-title = Traducir
window-auto-on = La traducción automática está activada: tus mensajes se traducen antes de enviarse.
window-auto-off = La traducción automática está desactivada.
window-hint = Escribe un código o un nombre en inglés. Usa auto para el origen, interface para el destino o un guion para usar los ajustes del plugin. Deja el campo vacío para mantener el valor actual.
language-interface = Idioma de la interfaz de Discord
window-save = Guardar
window-close = Cerrar
window-not-here = La ventana de Traducir necesita PhoeCord dentro de Phoenix; usa la pestaña de ajustes o /phoecord translate en su lugar.
setting-replace-text = Sustituir el texto del mensaje por la traducción cuando sea seguro; al editar un mensaje tuyo se partirá de la traducción
setting-quick-translate = Botón de traducción al pasar el cursor

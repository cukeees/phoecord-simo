# The /phoecord command. Every `/phoecord <name>` answer is rendered while this plugin runs, so
# the answers of other plugins' subcommands live here too, with the plugin id as key prefix.
plugins-header = PhoeCord eklentileri
plugin-off = `{ $id }` eklentisi kapalı. Açmak için `/phoecord toggle { $id }` kullan.
unknown-command = Bilinmeyen komut `{ $name }`.
toggle-unknown = `{ $id }` adlı bir eklenti yok. `/phoecord plugins` komutunu dene.
toggle-self = `{ $id }` kendini buradan kapatamaz; `phoecord disable { $id }` kullan.
toggle-on = `{ $id }` artık açık.
toggle-off = `{ $id }` artık kapalı.
toggle-reconnect = Discord yeniden bağlandığında geçerli olur (Ctrl+R).
toggle-failed = `{ $id }` açılamadı veya kapatılamadı: { $error }
owned-no-reply = `/phoecord { $name }` komutu çalışmadı. Eklenti açık mı? Açmak için `/phoecord toggle { $id }` kullan.
# fake_deafen
fake_deafen-on = Sahte sağırlaştırma **açık**: başkaları seni susturulmuş ve sağırlaştırılmış görür.
fake_deafen-off = Sahte sağırlaştırma **kapalı**.
fake_deafen-unknown-state = Bilinmeyen durum `{ $state }`. `on` veya `off` kullan.
# follow_user
follow_user-following = `{ $id }` ID'li kullanıcı takip ediliyor.
follow_user-trigger = Takip edilen kullanıcının kanalına katılınıyor.
follow_user-unfollowed = Artık kimse takip edilmiyor.
follow_user-bad-user = `{ $user }` bir kullanıcı ID'si veya bahsetme değil.

# AntiRickroll: `/phoecord rickrolls`.
anti_rickroll-none = Henüz rickroll bağlantısı görülmedi.
anti_rickroll-header = Rickroll bağlantısı içeren mesajlar: { $count }
anti_rickroll-line-known = { $channel } kanalı, { $message } mesajı: `{ $url }` bilinen bir rickroll.
anti_rickroll-line-custom = { $channel } kanalı, { $message } mesajı: `{ $url }` rickroll filtrelerinden biriyle eşleşiyor.

# VoiceChatUtilities: `/phoecord vcu`.
voice_chat_utilities-started = <#{ $channel }> kanalındaki { $count } üye için { $action } başlatıldı.
voice_chat_utilities-stopped = Çalışan { $count } iş durduruldu.
voice_chat_utilities-idle = Çalışan bir ses kanalı işlemi yok.
voice_chat_utilities-status-line = <#{ $channel }> kanalında { $action }: { $done }/{ $count } tamamlandı.
voice_chat_utilities-bad-action = Bilinmeyen işlem `{ $action }`. Şunlardan birini kullan: disconnect, mute, unmute, deafen, undeafen, move, stop, status.
voice_chat_utilities-need-channel = Ses kanalını ID veya bahsetme olarak belirt.
voice_chat_utilities-unknown-channel = `{ $channel }` kanalı bilinmiyor.
voice_chat_utilities-not-voice = <#{ $channel }> bir ses veya sahne kanalı değil.
voice_chat_utilities-need-target = Taşımak için bir hedef ses kanalı gerekli.
voice_chat_utilities-bad-target = `{ $channel }` aynı sunucuda başka bir ses kanalı değil.
voice_chat_utilities-empty = <#{ $channel }> kanalında kimse yok.
voice_chat_utilities-nobody = <#{ $channel }> kanalında senden başka kimse yok.

# rmcord: the command ran without the plugin handling the interaction (shown by the command plugin).
rmcord-no-reply = rmcord komutu çalışmadı. Eklenti açık mı? Açmak için `/phoecord toggle rmcord` kullan.

# SilentDelete: the command ran without the plugin handling the interaction (shown by the command plugin).
silent_delete-no-reply = SilentDelete komutu çalışmadı. Eklenti açık mı? Açmak için `/phoecord toggle silent_delete` kullan.
voice_chat_utilities-no-reply = Gösterilecek bir şey yok: `/phoecord vcu` olarak çalıştır.
# QuestMaster: `/phoecord quests`.
quest_master-opening = QuestMaster penceresi açılıyor.
quest_master-starting = QuestMaster başlatılıyor; ilerleme PhoeCord günlüğüne yazılır.
quest_master-already = QuestMaster zaten çalışıyor. `/phoecord quests status` durumunu gösterir; `/phoecord quests retry` yeniden başlatır.
quest_master-stopping = QuestMaster durduruluyor.
quest_master-not-running = QuestMaster çalışmıyor.
quest_master-retry = QuestMaster birazdan yeniden başlar; sonra `/phoecord quests start` ile görevleri seç.
quest_master-claiming = `{ $id }` görevinin ödülü alınıyor; sonuç günlüğe yazılır.
quest_master-claim-none = `{ $id }` görevinin alınacak ödülü yok.
quest_master-claim-missing = Görevi belirt: `/phoecord quests claim <quest id>`.
quest_master-unknown-action = Bilinmeyen işlem `{ $action }`. Şunlardan birini kullan: open, list, start, stop, status, claim, retry.
quest_master-list-empty = Henüz görev yüklenmedi; şimdi yükleniyor. Komutu birazdan yeniden çalıştır.
quest_master-list-header = Görevler: { $count }
quest_master-list-line = `{ $id }` { $name }: { $type }, { $label }: { $reward }
quest_master-status-header = QuestMaster: { $phase }, döngü #{ $loop }
quest_master-status-empty = Henüz iş yok.
quest_master-status-line = `{ $id }` { $name }: { $type }, { $state }, { $cur }/{ $max }
quest_master-phase-idle = çalışmıyor
quest_master-phase-loading = görevler yükleniyor
quest_master-phase-picker = `/phoecord quests start` bekleniyor
quest_master-phase-running = çalışıyor
quest_master-phase-finished = döngü bitti
quest_master-st-queue = sırada
quest_master-st-pending = beklemede
quest_master-st-running = çalışıyor
quest_master-st-completed = tamamlandı
quest_master-st-claimed = ödül alındı
quest_master-st-failed = yarıda kesildi
quest_master-st-enroll = işlem gerekli: görevi Discord'da kabul et
quest_master-st-claimable = tamamlandı, ödülü `/phoecord quests claim { $id }` ile al
quest_master-st-claim-waiting = ödül alınıyor...
quest_master-st-claim-failed = işlem gerekli: Discord'da captcha olup olmadığına bak
quest_master-consent-none = Yanıt bekleyen bir yetkilendirme yok.
quest_master-consent-other = Bekleyen yetkilendirme `{ $id }` uygulaması için.
quest_master-consent-yes = Başarım görevi için `{ $id }` uygulaması yetkilendiriliyor.
quest_master-consent-no = `{ $id }` uygulaması yetkilendirilmiyor.

# rmcord: answers of `/phoecord rmcord` and the progress lines of the script.
rmcord-warning = Uyarı: bir kullanıcı hesabında işlemleri otomatikleştirmek Discord'un Hizmet Koşulları'nı ihlal edebilir. Hesabına hız sınırı konabilir, hesabın askıya alınabilir veya yasaklanabilir; silinen mesajlar da geri gelmez. Bunu kullanmanın riski sana aittir; yazarların Discord ile bağlantısı yoktur ve sorumluluk kabul etmezler.
rmcord-help = **rmcord**: kendi mesajlarını toplu olarak sil. İşlemi `action` ile seç:
    `start`, `channels` içindeki kanallarda siler (ID'ler, virgül veya boşlukla ayrılmış). Filtreler: `from` ve `to` (yerel saatinle YYYY-MM-DDTHH:MM veya YYYY-MM-DD), `types` (text, image, video, link, embed, sound, file, sticker; varsayılan: tümü), `mode` ile birlikte `regex` (`include` eşleşenleri, `exclude` geri kalanları siler).
    `schedule` aynı seçenekleri ve `at` seçeneğini alır, o zaman başlar. `cancel` zamanlamayı iptal eder.
    `pause`, `resume` ve `stop` işlemi yönetir; `status` sayıları, kanalı ve tahmini kalan süreyi, `log` son ilerleme satırlarını gösterir.
    Mesajlar tek tek silinir: 10 saniyede bir arama sayfası, 0,6 saniyede bir silme; Discord hız sınırı koyarsa daha yavaş.
rmcord-not-signed-in = Henüz giriş yapılmadı: gateway'in bağlanmasını bekle, sonra tekrar dene.
rmcord-no-channels = `channels` için en az bir kanal ID'si ver.
rmcord-already-running = Zaten bir silme işlemi çalışıyor. Önce `/phoecord rmcord stop` ile durdur.
rmcord-started = { $count } kanalda mesajların silinmeye başlandı. `/phoecord rmcord status` ile takip et.
rmcord-schedule-failed = Zamanlayıcı ayarlanamadı: { $error }
rmcord-need-at = `at` değerini ver (YYYY-MM-DDTHH:MM, yerel saatinle).
rmcord-schedule-past = Bu zaman çoktan geçti.
rmcord-scheduled = Zamanlandı: { $when }.
rmcord-schedule-cancelled = Zamanlama iptal edildi.
rmcord-nothing-scheduled = Zamanlanmış bir şey yok.
rmcord-nothing-running = Çalışan bir silme işlemi yok.
rmcord-paused = Duraklatıldı.
rmcord-resumed = Devam ediyor.
rmcord-stopped = Durduruldu.
rmcord-bad-date = Geçerli bir tarih değil: `{ $value }`. YYYY-MM-DDTHH:MM (yerel saatinle) veya YYYY-MM-DD kullan.
rmcord-bad-type = Bilinmeyen mesaj türü: `{ $type }`. Türler: text, image, video, link, embed, sound, file, sticker.
rmcord-bad-mode = Bilinmeyen mod: `{ $mode }`. `include` veya `exclude` kullan.
rmcord-bad-action = Bilinmeyen eylem: `{ $action }`. start, schedule, cancel, pause, resume, stop, status, log veya help kullan.
rmcord-bad-regex = `regex` burada derlenmiyor ({ $error }), bu yüzden hiçbir şey başlatılmadı ve silinmedi. Look-around ve geri başvurular desteklenmiyor.
rmcord-empty-filter = `{ $filter }` filtresi boş, bu yüzden hiçbir şey başlatılmadı ve silinmedi. Bir değer ver veya filtreyi çıkar.
rmcord-mode-alone = `mode` yalnızca `regex` ile çalışır, bu yüzden hiçbir şey başlatılmadı ve silinmedi. Bir `regex` ekle veya `mode` seçeneğini çıkar.
rmcord-sched-busy = Zamanlanmış silme işlemi atlandı: başka bir işlem hâlâ çalışıyor.
rmcord-unknown = bilinmiyor
rmcord-status-idle = Henüz bir silme işlemi çalışmadı.
rmcord-state-running = çalışıyor
rmcord-state-paused = duraklatıldı
rmcord-state-stopped = durduruldu
rmcord-state-done = tamamlandı
rmcord-status = rmcord { $state }: silinen { $deleted } / { $total }, başarısız { $failed }. Arama gecikmesi { $search } ms, silme gecikmesi { $delete } ms.
rmcord-status-channel = Kanal: { $channel }
rmcord-status-eta = Bu kanal için tahmini kalan süre: { $eta }
rmcord-status-scheduled = Zamanlandı: { $when } ({ $count } kanal).
rmcord-log-empty = Henüz ilerleme satırı yok.
rmcord-log-searching = { $label } içinde aranıyor...
rmcord-log-not-found = { $id } kanalı bulunamadı, atlanıyor.
rmcord-log-archived = Alt başlık arşivlenmiş ve yeniden açılamadı, mesaj atlanıyor.
rmcord-log-delete-limited = Hız sınırına takıldı, { $wait } sn bekleniyor. Silme gecikmesi { $delay } ms oldu.
rmcord-log-delete-retry = Silinemedi ({ $status }), yeniden deneniyor... ({ $n }/{ $max })
rmcord-log-search-limited = Arama hız sınırına takıldı, { $wait } sn bekleniyor. Arama gecikmesi { $delay } ms oldu.
rmcord-log-not-indexed = Kanal henüz dizine eklenmemiş, bekleniyor...
rmcord-log-search-error = Arama hatası ({ $status }), { $label } atlanıyor.
rmcord-log-index-updating = Arama dizini güncelleniyor ({ $total } sonuç bekliyor), bekleniyor...
rmcord-log-no-more = { $label } içinde başka mesaj yok.
rmcord-log-skipped = Filtrelenen/silinemeyen { $count } mesaj atlandı, sonraki sayfa...
rmcord-log-paused = Duraklatıldı.
rmcord-log-resumed = Devam ediyor.
rmcord-log-stopped = Kullanıcı durdurdu.
rmcord-log-done = Hepsi tamam!
rmcord-log-deleted = { $channel } içinde silindi ({ $when }): { $content }
rmcord-log-failed = { $channel } içinde silinmedi ({ $when }), { $reason }: { $content }

# The channel menu entry and its windows
menu-rmcord-delete = Mesajlarımı sil
rmcord-confirm = { $channel } içindeki (ve alt başlıklarındaki) tüm mesajların silinsin mi? Bu geri alınamaz.
rmcord-window-delete = Sil
rmcord-window-cancel = İptal
rmcord-window-stop = Durdur
rmcord-window-close = Kapat
rmcord-no-window = Pencere gösterilemedi, bu yüzden hiçbir şey silinmedi.

# What a run left in place, and why (#541)
rmcord-log-gone = Zaten silinmiş (arama dizini geriden geliyor), devam ediliyor.
rmcord-log-index-stuck = Arama { $label } içinde hâlâ { $total } mesaj listeliyor ama hiçbirini döndürmüyor: burası bırakılıyor.
rmcord-log-threads = { $label } içinde alt başlıklar aranıyor...
rmcord-log-threads-found = { $label } içinde aranacak { $count } alt başlık var.
rmcord-log-threads-error = { $label } içindeki arşivlenmiş alt başlıklar listelenemedi ({ $status }).
rmcord-log-unarchived = Arşivlenmiş { $id } alt başlığı, içinde silmek için yeniden açıldı.
rmcord-log-unarchive-failed = Arşivlenmiş { $id } alt başlığı yeniden açılamadı (kilitli veya yetki yok).
rmcord-kept-system = istemcinin kendi { $count } bildirimi (sistem mesajları silinemez)
rmcord-kept-archived = arşivlenmiş alt başlıklarda { $count } mesaj
rmcord-kept-no-access = Discord'un reddettiği { $count } mesaj (erişim veya yetki yok)
rmcord-kept-failed = { $status } hatasıyla silinemeyen { $count } mesaj
rmcord-kept-no-answer = Discord'dan yanıt gelmediği için silinemeyen { $count } mesaj
rmcord-kept-unreachable = aramanın listelediği ama hiç döndürmediği { $count } mesaj
rmcord-report = { $deleted } mesaj silindi ({ $gone } mesaj zaten silinmişti).
rmcord-report-all = Sana ait hiçbir şey kalmadı.
rmcord-report-kept = Kalan { $count }: { $reasons }.
rmcord-report-filtered = { $count } mesaj filtrelerin nedeniyle atlandı.

# The title bar's button (#541)
rmcord-title-button = 🗑 rmcord
rmcord-title-idle = Mesajlarını silmek için bir kanal aç ve bu düğmeye yeniden tıkla ya da bir kanala sağ tıkla: Mesajlarımı sil. Filtreler ve zamanlama `/phoecord rmcord` komutunda.
rmcord-title-running = 🗑 rmcord: siliniyor (duraklat / durdur)
rmcord-title-paused = 🗑 rmcord: duraklatıldı (devam et / durdur)
menu-rmcord-running = Mesajlarımı sil: duraklat / durdur
rmcord-window-pause = Duraklat
rmcord-window-resume = Devam et
rmcord-progress = Silinen: { $deleted } / { $total }.

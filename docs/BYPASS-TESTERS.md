# Bypass: a test kit for volunteers on blocked networks

A part of [`BYPASS.md`](BYPASS.md) (experimental). For people in Russia and Turkey who offered to try it; each gets the part in their language and a link to the test build. It is in three languages because volunteers read it, not us. The setup window has no Turkish, so the Turkish and English parts name the buttons in English.

## For us: what comes back and how to read it

One file, `bypass-status.json`, and the `voice flow:` lines of `loader.log`. The provider is not in the file on purpose: the volunteer writes it.

`report` in the file is the story, oldest line first, times in UTC. It goes on after a restart and stays when the bypass is switched off (the newest 250 lines).

| Line | What it says |
|:---|:---|
| `PhoeCord <version> on <system>, <date>, times are UTC` | A new run began |
| `settings: mode light, driver not allowed, …` | What it may do. `mode off` is also what a proxy of the user's own gives |
| `a network that is new` / `… known from before` | The network changed (a VPN is one too); no name |
| `tried <step> (<time>): login …, chat …, media …` | One step and what each part did with it |
| `; the internet works` | All parts failed while other sites answer: a block |
| `; nothing else answers either: no internet` / `; Discord's status page says it is down` | Not a block, the ladder waits |
| `; the system's DNS lies` / `… is right` | Whether DNS-over-HTTPS was switched on because of it (`dns+…` from there on) |
| `; DNS-over-HTTPS does not answer` | The resolvers are blocked too, so nobody knows whether the DNS lies, and `dns` cannot help on this network |
| `voice with <step>: the server answers` / `… does not answer` | A call's outcome with that step |
| `flow has <n> strategies` | The driver's service answers |
| `flow: Start("…"): …` | That strategy did not start: `Gone` the service cannot be used, `Refused("files…")` often an antivirus, `OtherTool` another bypass tool |
| `a connection for <part> died like a blocked one` | Three within a minute and it looks again |
| `now <phase>, step …, voice …` | Where it settled |

How a part failed tells the kind of filter:

| Words | Usual cause |
|:---|:---|
| `has no address`, `is answered by somebody else` | DNS: no answer, or a block page |
| `fails at connecting (silence)` or `(refused)` | The address itself is blocked. No light step can help |
| `fails at the TLS hello (reset)` or `(silence)` | The filter reads the server's name. Cutting the hello is meant for this |
| `fails after <n> KB (silence)` | The connection is frozen after its start, usually near 16 KB (counted with the TLS handshake) |

The `voice flow:` lines are needed because the file cannot say that the voice hook never went in: `off (…)` names the reason, `in discord_media_core.dll` means it is in, `fakes "<recipe>"` what was sent. No `voice with` line in the file and no `the voice server …` line in the log: no call was judged.

Voice climbs one step for each connection that failed, the four light recipes before Flow. Ten minutes may end before Flow had its turn for voice: then the last `voice with` line names a light step, and the result says nothing about Flow and voice.

Not in either: what Discord does before its window opens (its updater), and how a voice call sounds. The volunteer writes both.

---

## Русский

**Спасибо, что помогаете.** Проверка занимает не больше 10 минут. Это эксперимент: может ничего не сработать, и такой результат нам тоже нужен.

**Заранее** (можно с вашим обычным VPN):

- Нужен компьютер с Windows 10 или 11.
- Поставьте сборку PhoeCord по ссылке, которую вам дали. В её окне поставьте **Discord Phoenix**, откройте его оттуда и войдите в аккаунт.
- Закройте Discord полностью, в том числе в трее. Выключите VPN, zapret, GoodbyeDPI и похожие программы. Закройте Valorant и FACEIT.

**Шаг 1. Без драйвера (4 минуты)**

1. В окне PhoeCord откройте вкладку **Обход блокировок** и включите **Пробиваться к Discord, если он заблокирован**. **Как далеко заходить**: **Без драйвера**.
2. Откройте Discord из окна PhoeCord. Подождите до 3 минут, пока на вкладке не появится **Discord отвечает** или **В этой сети ничего не сработало**.
3. Если отвечает: откройте чат с картинками, потом зайдите в голосовой канал. Не подключается? Побудьте в нём минуту: PhoeCord за это время пробует другие способы. Потом выйдите и зайдите ещё раз.

Всё работает, и голос тоже? Переходите к шагу 3.

**Шаг 2. С драйвером (5 минут).** Нужны права администратора. Не хотите ставить драйвер, пропустите этот шаг.

1. Нажмите **Скачать Flow**, потом **Скачать и установить** и разрешите. Антивирус заблокировал файл? Напишите об этом и переходите к шагу 3.
2. Подождите до 4 минут, потом снова проверьте чат и картинки. С голосом так же: минута в канале, выйти, зайти ещё раз.

**Шаг 3. Что прислать (1 минута)**

1. Нажмите Win+R, вставьте `%LOCALAPPDATA%\PhoeCord` и нажмите Enter. Пришлите файл **`bypass-status.json`**.
2. Откройте PowerShell, вставьте эту строку и нажмите Enter. Нужные строки окажутся в буфере обмена, вставьте их в сообщение:

   ```powershell
   Select-String "voice flow:" "$env:LOCALAPPDATA\PhoeCord\loader.log" | ForEach-Object Line | Select-Object -Last 40 | clip
   ```

3. Напишите: провайдер; домашний интернет или мобильный; открылось ли окно Discord; работали ли чат, картинки и голос на шаге 1 и на шаге 2.

В файле и в этих строках нет ваших сообщений, имени, аккаунта, IP-адресов и названия сети. Другие файлы из папки не присылайте.

**Убрать всё:** на той же вкладке нажмите **Удалить** на карточке Flow и выключите переключатель. Сам PhoeCord удаляется как обычная программа.

---

## Türkçe

**Yardımınız için teşekkürler.** Test en fazla 10 dakika sürer. Bu bir deneme: hiçbir şey işe yaramayabilir, o sonuç da bize lazım.

**Önceden** (her zamanki VPN'iniz açık olabilir):

- Windows 10 veya 11 yüklü bir bilgisayar gerekir.
- Size verilen bağlantıdaki PhoeCord sürümünü kurun. PhoeCord penceresinden **Discord Phoenix**'i kurun, oradan açın ve hesabınıza girin.
- Discord'u tamamen kapatın (sistem tepsisinden de). VPN, zapret, GoodbyeDPI ve benzeri programları kapatın. Valorant ve FACEIT'i kapatın.

**1. Adım: sürücüsüz (4 dakika)**

1. PhoeCord penceresinde **Bypass** sekmesini açın ve **Get through to Discord when it is blocked** seçeneğini açın. **How far to go**: **Without a driver**.
2. Discord'u PhoeCord penceresinden açın. Sekmede **Discord answers** veya **Nothing worked on this network** yazana kadar en fazla 3 dakika bekleyin.
3. Yanıt veriyorsa: içinde resim olan bir sohbet açın, sonra bir ses kanalına girin. Bağlanmıyor mu? Bir dakika kanalda kalın: PhoeCord bu sırada başka yöntemler dener. Sonra çıkıp bir kez daha girin.

Ses dahil her şey çalışıyor mu? 3. adıma geçin.

**2. Adım: sürücüyle (5 dakika).** Yönetici izni gerekir. Sürücü kurmak istemiyorsanız bu adımı atlayın.

1. **Download Flow** düğmesine, sonra **Download and install** düğmesine basın ve izin verin. Antivirüs bir dosyayı engelledi mi? Bunu yazın ve 3. adıma geçin.
2. En fazla 4 dakika bekleyin, sonra sohbeti ve resimleri yeniden deneyin. Ses için de aynısı: kanalda bir dakika kalın, çıkın, bir kez daha girin.

**3. Adım: ne göndereceksiniz (1 dakika)**

1. Win+R tuşlarına basın, `%LOCALAPPDATA%\PhoeCord` yazın ve Enter'a basın. **`bypass-status.json`** dosyasını gönderin.
2. PowerShell'i açın, bu satırı yapıştırın ve Enter'a basın. Gerekli satırlar panoya kopyalanır, mesajınıza yapıştırın:

   ```powershell
   Select-String "voice flow:" "$env:LOCALAPPDATA\PhoeCord\loader.log" | ForEach-Object Line | Select-Object -Last 40 | clip
   ```

3. Şunları yazın: internet sağlayıcınız; ev interneti mi mobil mi; Discord penceresi açıldı mı; 1. ve 2. adımda sohbet, resimler ve ses çalıştı mı.

Dosyada ve bu satırlarda mesajlarınız, adınız, hesabınız, IP adresleriniz ve ağınızın adı yoktur. Klasördeki başka dosyaları göndermeyin.

**Her şeyi kaldırmak için:** aynı sekmede Flow kartındaki **Remove** düğmesine basın ve anahtarı kapatın. PhoeCord'un kendisi normal bir program gibi kaldırılır.

---

## English

**Thank you for helping.** The test takes 10 minutes at most. It is an experiment: maybe nothing will work, and we need that result too.

**Beforehand** (your usual VPN may be on):

- You need a computer with Windows 10 or 11.
- Install the PhoeCord build from the link you were given. In its window install **Discord Phoenix**, open it from there and sign in.
- Close Discord completely, also in the tray. Switch off your VPN, zapret, GoodbyeDPI and the like. Close Valorant and FACEIT.

**Step 1. Without a driver (4 minutes)**

1. In the PhoeCord window open the **Bypass** tab and turn on **Get through to Discord when it is blocked**. **How far to go**: **Without a driver**.
2. Open Discord from the PhoeCord window. Wait up to 3 minutes until the tab says **Discord answers** or **Nothing worked on this network**.
3. If it answers: open a chat with pictures, then join a voice channel. It does not connect? Stay in it for a minute: PhoeCord tries other methods meanwhile. Then leave and join once more.

Everything works, voice too? Go to step 3.

**Step 2. With the driver (5 minutes).** It needs administrator rights. If you do not want to install a driver, skip this step.

1. Press **Download Flow**, then **Download and install**, and allow it. An antivirus blocked a file? Write that down and go to step 3.
2. Wait up to 4 minutes, then try chat and pictures again. The same for voice: a minute in the channel, leave, join once more.

**Step 3. What to send (1 minute)**

1. Press Win+R, paste `%LOCALAPPDATA%\PhoeCord` and press Enter. Send the file **`bypass-status.json`**.
2. Open PowerShell, paste this line and press Enter. The lines we need are then on your clipboard; paste them into your message:

   ```powershell
   Select-String "voice flow:" "$env:LOCALAPPDATA\PhoeCord\loader.log" | ForEach-Object Line | Select-Object -Last 40 | clip
   ```

3. Write: your provider; home or mobile internet; whether Discord's window opened; whether chat, pictures and voice worked in step 1 and in step 2.

The file and these lines hold none of your messages, nor your name, account, IP addresses or network's name. Please do not send other files from that folder.

**To remove everything:** on the same tab press **Remove** on the Flow card and turn the switch off. PhoeCord itself is uninstalled like any program.

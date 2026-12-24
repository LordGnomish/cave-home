# cave-home UI language

**Normative.** This is the source-of-truth translation matrix
between cave-home's technical implementation and the home-world
vocabulary the Portal + Mobile app are allowed to show end-users.
Required by **Charter §6.3** and **ADR-007** (grandma-friendly UX
mandate).

Any UI surface shipping a term not on this table — or surfacing a
"never show in UI" technical concept — fails review.

Last updated: 2026-05-14.

---

## Translation matrix

| Technical concept                          | How it appears in the UI                                                |
| ------------------------------------------ | ----------------------------------------------------------------------- |
| K3s cluster / node                         | "Ev Hub'ları" (Ana hub, Kamera hub, Ek hub)                             |
| Pod / container                            | "Eklenti" (Frigate eklentisi, sensör eklentisi)                         |
| Deployment / StatefulSet / DaemonSet       | *(invisible)* — UI shows only "Eklenti çalışıyor / durduruldu"          |
| MQTT topic / QoS / retain                  | *(invisible)* — "Cihaz konuşuyor / sessiz"                              |
| Zigbee PAN-ID / channel / network key      | *(invisible)* — "Zigbee ağı oluştur" button                             |
| Z-Wave network key / DSK                   | *(invisible)* — "Z-Wave ağı oluştur" button                             |
| Matter commissioning code                  | *(invisible — QR scan)* — "Matter cihazı ekle"                          |
| Modbus register / function code            | *(invisible)* — "Solar üretim: 4.2 kW"                                  |
| OBIS code                                  | *(invisible)* — "Bugün şebeke kullanımı: 12.4 kWh"                      |
| etcd / kine                                | *(invisible)* — "Yedek aktif, son yedek: 5 dk önce"                     |
| Helm chart                                 | *(invisible)* — "Eklenti mağazasından yükle"                            |
| Persona / RBAC role                        | "Aile rolü" (Yönetici / Üye / Misafir / Çocuk)                          |
| ConfigMap / Secret                         | *(invisible)* — "Cihaz ayarları" (one screen)                           |
| Manifest YAML                              | *(invisible)* — UI buttons + sliders                                    |
| LoadBalancer / Ingress                     | *(invisible)* — "Eve dışarıdan erişim aç / kapat" toggle                |
| Token / Certificate                        | *(invisible)* — abstracted as a **QR code** the user scans              |
| Join URL / cluster token                   | *(invisible)* — embedded in the QR code                                 |
| WireGuard peer / public key                | *(invisible)* — "Evden uzakta erişim" toggle                            |
| Container image registry                   | *(invisible)* — "Eklenti mağazası"                                      |
| Crash / OOMKilled / CrashLoopBackOff       | "Eklenti bir sorun yaşadı — yeniden başlatıyoruz" + automatic recovery  |
| kubelet / kube-proxy / apiserver           | *(invisible — never named)*                                             |
| CNI / pod network / VXLAN                  | *(invisible)* — "Eklentiler birbirleriyle konuşuyor" (status)           |
| Stack trace / log line / pod ID            | *(invisible in normal UI; visible in Developer view only)*              |

### Settings → "Developer view" toggle

Off by default. When the user enables it (Portal only — Mobile app
does **not** expose the toggle):

- Cluster topology page surfaces node names, K3s status, kine
  health, CNI status.
- Container logs become viewable per "Eklenti".
- Manifest editor (YAML) opens for power users.
- Raw MQTT traffic inspector.
- Anonymised debug bundle can be attached to a support / bug
  report.

Even with Developer view on, the **default routing** of the home-
world UI does not change. Developer view adds *additional* pages,
never relabels existing ones.

---

## Wording conventions

These conventions apply across all locales:

- **Devices over technology.** "Salon lambası" (Living-room lamp)
  is shown, not "Philips Hue White v2 RGB BT-mesh".
- **Outcomes over operations.** "Yedek aktif" (Backup active),
  not "etcd snapshot succeeded at 22:14:03 UTC".
- **People over roles.** "Aile" (Family), not "User group" or
  "RBAC subjects".
- **Rooms over hierarchies.** Rooms are first-class; "areas",
  "zones", "tags", and "groups" are implementation details
  underneath.
- **Status over state.** "Hub çevrimdışı" (Hub offline) for the
  end-user; "kubelet NotReady" only in Developer view.

## Words on the pages of the Portal

Proposed 2026-12-23, together with the first page of the Portal. The
same texts are in `crates/cave-home-portal/src/words.rs`; a test compares
the two. The short words of a tile that several kinds of device share ("On",
"Open", "Turn off", "Not responding", …) are in
`crates/cave-home-portal/src/label.rs`. What a sensor calls on and off is up to
its class in Home Assistant; one without a class here is "On" or "Off".

`{}` is the place for a value.

| Where | Turkish | English | German |
| ----- | ------- | ------- | ------ |
| Name of a home nobody has named | Evimiz | Our home | Unser Zuhause |
| Links to the rooms | Odalar | Rooms | Räume |
| Device whose name is empty | Adsız cihaz | Device without a name | Gerät ohne Namen |
| Room whose name is empty | Adsız oda | Room without a name | Raum ohne Namen |
| Lamp, lock or door that has not said how it is since the home was started | Bilinmiyor | Unknown | Unbekannt |
| Door or blind: it is opening | Açılıyor | Opening | Öffnet sich |
| … it is closing | Kapanıyor | Closing | Schließt sich |
| Lock: it is locking | Kilitleniyor | Locking | Wird verriegelt |
| … it is unlocking | Kilidi açılıyor | Unlocking | Wird entriegelt |
| … it is stuck | Sıkıştı | Jammed | Klemmt |
| Sensor for smoke, water, motion and the like: there is some | Algılandı | Detected | Erkannt |
| … there is none | Algılanmadı | Nothing detected | Nichts erkannt |
| Sensor for a battery: change it soon | Bitmek üzere | Nearly empty | Fast leer |
| … it is fine | İyi | Good | Gut |
| Sensor for danger: there is some | Güvenli değil | Not safe | Nicht sicher |
| … there is none | Güvenli | Safe | Sicher |
| Sensor for a person: at home | Evde | At home | Zuhause |
| … not at home | Dışarıda | Away | Unterwegs |
| Device on mains power does not answer | Elektriği var mı, kontrol et. | Check that it has power. | Prüfe, ob es Strom hat. |
| Device with a battery does not answer | Pili bitmiş olabilir. Yenisini dene. | Its battery may be empty. Try a new one. | Vielleicht ist die Batterie leer. Versuche es mit einer neuen. |
| Room: heading of its devices, for a screen reader | Cihazlar | Devices | Geräte |
| Room without a device | Bu odada henüz bir şey yok. Bir cihazı aç ve orada bu odayı seç. | There is nothing in this room yet. Open a device and choose the room there. | In diesem Raum ist noch nichts. Öffne ein Gerät und wähle dort den Raum. |
| Page of a room with something that has no tile yet | Bu odada burada henüz sayfası olmayan bir şey var. | There is something in this room that has no page here yet. | In diesem Raum ist etwas, das hier noch keine Seite hat. |
| Home: above the names of the rooms without a tile | Diğer odalar | Other rooms | Weitere Räume |
| Room without a device: button | Bu odayı kaldır | Remove this room | Diesen Raum entfernen |
| Room or home: button for all lights | Tüm ışıkları kapat | All lights off | Alle Lichter aus |
| Room or home: button for all blinds | Tüm panjurları indir | All blinds down | Alle Rollläden runter |
| … behind it, before the names of doors, windows and what has not said what it is | Bunlar da kapansın mı? | Close these too? | Das auch schließen? |
| … the same where nothing has said that it is a blind | Bunlar kapansın mı? | Close these? | Das schließen? |
| … the answer that leaves them alone | Hayır, yalnızca panjurlar | No, only the blinds | Nein, nur die Rollläden |
| … the answer that closes them as well | Evet, hepsini kapat | Yes, close everything | Ja, alles schließen |
| Home without a device | İlk cihazını böyle eklersin | How to add your first device | So fügst du dein erstes Gerät hinzu |
| First device, step 1 | Cihazı, örneğin bir lambayı, Wi-Fi ağına bağla. Nasıl yapılacağı kılavuzunda yazar. | Connect the device, a lamp for example, to your Wi-Fi. Its instructions say how. | Verbinde das Gerät, zum Beispiel eine Lampe, mit deinem WLAN. Wie das geht, steht in seiner Anleitung. |
| First device, step 2 | Cihazın ayarlarını aç ve şunları gir: | Open the settings of the device and enter this: | Öffne die Einstellungen des Geräts und trage das hier ein: |
| First device, step 3 | Cihaz bundan sonra bu sayfada görünür. | The device then appears on this page. | Danach erscheint das Gerät auf dieser Seite. |
| First device: where the home is | Adres | Address | Adresse |
| First device, sign-in | Ad | Name | Name |
| First device, sign-in | Şifre | Password | Passwort |
| First device: `{}` is a file name | Hub'ındaki {} dosyasında yazıyor. | It is in the file {} on your hub. | Es steht in der Datei {} auf deinem Hub. |
| Page does not hear from the hub | Evinle bağlantı koptu. Gördüklerin güncel olmayabilir. Wi-Fi bağlantını kontrol et. | The connection to your home is lost. What you see may be out of date. Check your Wi-Fi. | Die Verbindung zu deinem Zuhause ist unterbrochen. Was du siehst, ist vielleicht nicht mehr aktuell. Prüfe dein WLAN. |
| Page hears from the hub again | Evinle yeniden bağlantı kuruldu. | Connected to your home again. | Wieder mit deinem Zuhause verbunden. |
| A lock, a blind or a door is on its way | Hareket ediyor. Yarım dakika sürebilir. | It is moving. That can take half a minute. | Es bewegt sich. Das kann eine halbe Minute dauern. |
| Button or sign-in did nothing | Olmadı. Biraz bekle ve yeniden dene. | That did not work. Wait a moment and try again. | Das hat nicht geklappt. Warte einen Moment und versuche es noch einmal. |
| Page does not update by itself | Bu sayfa, açıldığı andaki durumu gösterir. Değişiklikleri görmek için sayfayı yenile. | This page shows how things were when it was opened. Load it again to see what has changed. | Diese Seite zeigt, wie es beim Öffnen war. Lade sie neu, um Änderungen zu sehen. |
| Links at the top of a page: to the home and to the room | Geri | Back | Zurück |
| Device: since when it is as it is | Son değişiklik: {} | Last change: {} | Letzte Änderung: {} |
| … before the time: the day before today | dün | yesterday | gestern |
| … the day after today | yarın | tomorrow | morgen |
| … before the time: the month | Ocak | January | Januar |
| … | Şubat | February | Februar |
| … | Mart | March | März |
| … | Nisan | April | April |
| … | Mayıs | May | Mai |
| … | Haziran | June | Juni |
| … | Temmuz | July | Juli |
| … | Ağustos | August | August |
| … | Eylül | September | September |
| … | Ekim | October | Oktober |
| … | Kasım | November | November |
| … | Aralık | December | Dezember |
| Light: slider | Parlaklık | Brightness | Helligkeit |
| … button at its left end | Daha karanlık | Darker | Dunkler |
| … button at its right end | Daha aydınlık | Brighter | Heller |
| Light: slider from warm to cold | Beyaz ışık | White light | Weißes Licht |
| … its left end | Sıcak | Warm | Warm |
| … its right end | Soğuk | Cold | Kalt |
| … button at its left end | Daha sıcak | Warmer | Wärmer |
| … button at its right end | Daha soğuk | Colder | Kälter |
| Light: it shows a warm white | Sıcak beyaz | Warm white | Warmweiß |
| … a white, also as one of the colours | Beyaz | White | Weiß |
| … a cold white | Soğuk beyaz | Cold white | Kaltweiß |
| Light: above its colours | Renk | Colour | Farbe |
| … a colour | Kırmızı | Red | Rot |
| … | Turuncu | Orange | Orange |
| … | Sarı | Yellow | Gelb |
| … | Yeşil | Green | Grün |
| … | Turkuaz | Turquoise | Türkis |
| … | Mavi | Blue | Blau |
| … | Mor | Purple | Lila |
| … | Pembe | Pink | Pink |
| … field for all other colours | Başka bir renk | Another colour | Andere Farbe |
| Light: list of its effects | Efekt | Effect | Effekt |
| … while it plays none | Bir efekt seç | Choose an effect | Effekt wählen |
| Blind or door: slider | Ne kadar açık | How far open | Wie weit offen |
| … button at its left end | Biraz kapat | Close a little | Etwas schließen |
| … button at its right end, and the other answer for a garage that can stop on its way | Biraz aç | Open a little | Etwas öffnen |
| Blind or door: button | Durdur | Stop | Stopp |
| Blind: its slats | Lameller | Slats | Lamellen |
| Thermostat: how warm it is | Şimdi | Now | Jetzt |
| … how warm it is to be | İstenen | Wanted | Gewünscht |
| … the lower one of two temperatures | En az | Not colder than | Nicht kälter als |
| … the upper one | En çok | Not warmer than | Nicht wärmer als |
| … what it does at this moment | Şu an ısıtıyor | Heating now | Heizt gerade |
| … | Şu an soğutuyor | Cooling now | Kühlt gerade |
| … | Şu an nem alıyor | Drying now | Entfeuchtet gerade |
| … above the list of what it can do | Çalışma şekli | Mode | Betriebsart |
| … in that list, and in the one of its fan | Otomatik | Automatic | Automatisch |
| … | Isıtma ve soğutma | Heating and cooling | Heizen und kühlen |
| … | Isıtma | Heating | Heizen |
| … | Soğutma | Cooling | Kühlen |
| … | Nem alma | Drying | Entfeuchten |
| … | Yalnızca fan | Fan only | Nur Lüfter |
| … above the list of its programmes | Program | Programme | Programm |
| … in that list | Yok | None | Keines |
| … | Enerji tasarrufu | Saving energy | Energie sparen |
| … | Tam güç | Full power | Volle Leistung |
| … | Konfor | Comfort | Komfort |
| … | Uyku | Sleep | Schlafen |
| … | Harekete göre | By movement | Nach Bewegung |
| … above the list for its fan | Fan hızı | Fan speed | Lüfterstufe |
| … in that list | Düşük | Low | Niedrig |
| … | Orta | Medium | Mittel |
| … | Yüksek | High | Hoch |
| Fan: button at the left end of the slider for its speed | Daha yavaş | Slower | Langsamer |
| … button at its right end | Daha hızlı | Faster | Schneller |
| Player: it plays | Oynatılıyor | Playing | Läuft |
| … it waits | Duraklatıldı | Paused | Pause |
| … button | Oynat | Play | Abspielen |
| … | Duraklat | Pause | Pause |
| … button that is a drawing, for a screen reader | Önceki parça | Previous track | Vorheriger Titel |
| … | Sonraki parça | Next track | Nächster Titel |
| Player: slider | Ses düzeyi | Volume | Lautstärke |
| … button at its left end | Sesi azalt | Quieter | Leiser |
| … button at its right end | Sesi artır | Louder | Lauter |
| … it is silent | Sessiz | Muted | Stumm |
| … button for that | Sesi kapat | Mute | Ton aus |
| … button for the end of it | Sesi aç | Sound on | Ton an |
| Player: above the list of where the sound can come from | Kaynak | Source | Quelle |
| Any list: the device has not said which one it is | Lütfen seç | Please choose | Bitte wählen |
| Garage, gate or door: before it opens, with its name and its room | {} açılsın mı? | Open {}? | {} öffnen? |
| … the answer | Evet, aç | Yes, open | Ja, öffnen |
| Lock: before it is unlocked, with its name and its room | {}: kilit açılsın mı? | Unlock {}? | {} entriegeln? |
| … the answer | Evet, kilidi aç | Yes, unlock | Ja, entriegeln |
| Lock: the field for the code that it wants | Kod | Code | Code |
| Slider, colour or list on a page that does not update by itself: button | Uygula | Set | Übernehmen |
| Device: above what else belongs to it | Aynı cihazdan | Also from this device | Vom selben Gerät |
| Device: opens the form for its name and its room | Ad ve oda | Name and room | Name und Raum |
| … field for the room | Oda | Room | Raum |
| … in place of a room | Oda yok | No room | Kein Raum |
| … field for a room there is not yet | Ya da yeni bir oda | Or a new room | Oder ein neuer Raum |
| … whether the rest of the device goes there too | Aynı cihazdan olan her şey birlikte gelsin | Take everything from this device along | Alles vom selben Gerät mitnehmen |
| … button | Kaydet | Save | Speichern |
| Room: opens the form for its name | Odanın adını değiştir | Rename this room | Raum umbenennen |
| Sign-in: heading, button | Giriş yap | Sign in | Anmelden |
| Sign-in: wrong password | Şifre doğru değil. Kontrol et ve yeniden dene. | The password is not right. Check it and try again. | Das Passwort stimmt nicht. Prüfe es und versuche es noch einmal. |
| … after some others, so that the next try has to wait | Bir sonraki deneme birkaç saniye sürebilir. | The next try can take a few seconds. | Der nächste Versuch kann ein paar Sekunden dauern. |
| Sign-in: too many others at the same moment | Şu anda başkaları giriş yapıyor. Biraz bekle ve yeniden dene. | Others are signing in right now. Wait a moment and try again. | Gerade melden sich andere an. Warte einen Moment und versuche es noch einmal. |
| Sign-in: the browser has not sent back the cookie of the page | Olmadı. Yeniden dene. Yine olursa bu sayfayı başka bir uygulamayla ya da başka bir telefonda veya bilgisayarda aç. | That did not work. Try again. If it happens again, open this page in another app, or on another phone or computer. | Das hat nicht geklappt. Versuche es noch einmal. Wenn es wieder passiert, öffne diese Seite mit einer anderen App oder auf einem anderen Handy oder Computer. |
| Sign-in: somebody has signed out, and the hub could not write that down | Çıkış yapıldı, ama yalnızca merkezin yeniden başlayana kadar: diski ya da hafıza kartı yeni bir şey kaydetmiyor. Ona bir bak, sonra bir kez daha çıkış yap. | You are signed out, but only until your hub starts again: its disk or memory card takes nothing new. Have a look at that, and then sign out once more. | Du bist abgemeldet, aber nur bis dein Hub neu startet: Seine Festplatte oder Speicherkarte nimmt nichts Neues an. Sieh dort nach und melde dich dann noch einmal ab. |
| Sign-out: heading, link at the end of the home | Çıkış yap | Sign out | Abmelden |
| … button for this phone, tablet or computer | Buradan çıkış yap | Sign out here | Hier abmelden |
| … button for all of them | Her yerden çıkış yap | Sign out everywhere | Überall abmelden |
| … below the buttons | Her yer: bütün telefonlar, tabletler ve bilgisayarlar. Şifreyi bilen herkes yeniden giriş yapabilir. | Everywhere means every phone, every tablet and every computer. Whoever knows the password can sign in again. | Überall heißt: auf jedem Handy, jedem Tablet und jedem Computer. Wer das Passwort kennt, kann sich wieder anmelden. |
| Link on every page about a problem | Ana sayfaya dön | Back to your home | Zurück zu deinem Zuhause |
| No page at this address | Böyle bir sayfa yok | This page does not exist | Diese Seite gibt es nicht |
| … what to do | Ana sayfaya dön ve oradan devam et. | Go back to your home and start from there. | Geh zurück zu deinem Zuhause und fang dort an. |
| Form no longer valid | Bu sayfa çok uzun süre açık kaldı | This page was open for too long | Diese Seite war zu lange offen |
| … what to do | Hiçbir şey değişmedi. Ana sayfaya dön ve düğmeye yeniden bas. | Nothing was changed. Go back to your home and press the button again. | Es wurde nichts geändert. Geh zurück zu deinem Zuhause und drücke den Knopf noch einmal. |
| … what to do, on that page itself | Hiçbir şey değişmedi. Yeniden dene. | Nothing was changed. Try again. | Es wurde nichts geändert. Versuche es noch einmal. |
| Device was removed | Bu cihaz artık evinde değil | This device is no longer in your home | Dieses Gerät ist nicht mehr in deinem Zuhause |
| … what to do | Ana sayfaya dön. Cihazı hâlâ kullanıyorsan onu yeniden ekle. | Go back to your home. If you still use the device, add it again. | Geh zurück zu deinem Zuhause. Wenn du das Gerät noch benutzt, füge es neu hinzu. |
| … what to do, on a page about something else | Hâlâ kullanıyorsan onu yeniden ekle. | If you still use it, add it again. | Wenn du es noch benutzt, füge es neu hinzu. |
| Device did not take the command | Cihaz yanıt vermiyor | The device is not responding | Das Gerät antwortet nicht |
| … what to do | Elektriği var mı, kontrol et ve yeniden dene. | Check that it has power and try again. | Prüfe, ob es Strom hat, und versuche es noch einmal. |
| All lights or blinds: one of them did not take the command | Bazı cihazlar yanıt vermedi | Not everything has responded | Nicht alles hat geantwortet |
| … what to do | Nelerin değişmediğine bak ve elektriği var mı, kontrol et. | Look what has not changed, and check that it has power. | Sieh nach, was sich nicht geändert hat, und prüfe, ob es Strom hat. |
| Device cannot do what it was asked for | Cihaz bunu yapamıyor | The device cannot do that | Das kann das Gerät nicht |
| … what to do | Hiçbir şey değişmedi. Cihazın kendisine bak ya da başka bir şey dene. | Nothing was changed. Look at the device itself, or try something else. | Es wurde nichts geändert. Sieh am Gerät selbst nach oder versuche etwas anderes. |
| A device was asked, and has not done it | Cihaz bunu yapmadı | The device has not done it | Das Gerät hat es nicht getan |
| … what to do | Ona bir bak, kod yazdıysan onu da kontrol et. Sonra yeniden dene. | Have a look at it, and check the code if you have typed one. Then try again. | Sieh dort nach, und prüfe den Code, wenn du einen eingegeben hast. Versuche es dann noch einmal. |
| Lock wants another code | Kod doğru değil | The code is not right | Der Code stimmt nicht |
| … what to do | Kontrol et ve yeniden dene. | Check it and try again. | Prüfe ihn und versuche es noch einmal. |
| Lock: it has had five codes that did not work | Kilit şu anda kod kabul etmiyor | The lock takes no code at the moment | Das Schloss nimmt gerade keinen Code an |
| … what to do | İşe yaramayan beş koddan sonra bir dakika bekler. Sonra yeniden dene. | After five that did not work it waits for a minute. Then try again. | Nach fünf, die nicht funktioniert haben, wartet es eine Minute. Versuche es dann noch einmal. |
| Garage, gate, door or lock: a page of before has not asked | Henüz bir şey açılmadı | Nothing has opened yet | Es wurde noch nichts geöffnet |
| … what to do | Düğmeye bir kez daha bas ve soruyu yanıtla. | Press the button once more and answer the question. | Drücke den Knopf noch einmal und beantworte die Frage. |
| … for somebody who sees the question | Önce soruyu yanıtla. | Answer the question first. | Beantworte zuerst die Frage. |
| Room was removed | Bu oda artık evinde değil | This room is no longer in your home | Dieser Raum ist nicht mehr in deinem Zuhause |
| … what to do about a device that was to go there | Hiçbir şey değişmedi. Başka bir oda seç. | Nothing was changed. Choose another room. | Es wurde nichts geändert. Wähle einen anderen Raum. |
| Room: another one has the name | Bu adda bir oda zaten var | There is a room with this name already | Einen Raum mit diesem Namen gibt es schon |
| Room: a name without a letter or a digit | Odanın adında harf ya da rakam olmalı | A room needs a name with letters or digits | Ein Raum braucht einen Namen mit Buchstaben oder Ziffern |
| … what to do, for both | Hiçbir şey değişmedi. Başka bir ad yaz. | Nothing was changed. Write another name. | Es wurde nichts geändert. Schreib einen anderen Namen. |
| Anything else that went wrong | Hub'ında bir sorun oldu | Your hub had a problem | Dein Hub hatte ein Problem |
| … what to do | Biraz bekle ve yeniden dene. Yine olursa hub'ını yeniden başlat. | Wait a moment and try again. If it happens again, restart your hub. | Warte einen Moment und versuche es noch einmal. Wenn es wieder passiert, starte deinen Hub neu. |

## What the Portal says at the hub

Proposed 2026-12-23, together with the server of the Portal
(`crates/cave-home-portal-server`). These sentences are not on a page. They
are for the person at the hub, in its log and in the file with the sign-in
of the family, and for now the program has them in English only. A test in
`src/words.rs` of that crate compares the English ones.

`{}` is the place for a value. A sentence begins with a small letter,
because the log puts `cave-home:` in front of it.

| Where | Turkish | English | German |
| ----- | ------- | ------- | ------ |
| The folder for everything the home remembers cannot be written | `{}` veri klasörüne yazılamıyor ({}) — onu cave-home'un yazabileceği hâle getir ya da `--data-dir` ile başka bir klasör seç | the data folder `{}` cannot be written ({}) — make it writable for cave-home, or choose another one with `--data-dir` | in den Datenordner `{}` kann nicht geschrieben werden ({}) — mach ihn für cave-home beschreibbar oder wähle mit `--data-dir` einen anderen |
| Sign-in of the family: the file cannot be read | ailenin giriş bilgileri `{}` dosyasından okunamıyor ({}) — dosyayı cave-home'un okuyabileceği hâle getir | the sign-in for your family in `{}` cannot be read ({}) — make the file readable for cave-home | die Anmeldedaten deiner Familie in `{}` können nicht gelesen werden ({}) — mach die Datei für cave-home lesbar |
| … others can read the file too | bu bilgisayarın başka kullanıcıları ailenin `{}` dosyasındaki giriş bilgilerini okuyabilir ya da değiştirebilir — `chmod 600 {}` ile dosyayı yeniden yalnızca sana açık yap; birisi onu görmüş olabilirse dosyayı sil, bir sonraki açılış yeni giriş bilgileri oluşturur | other users of this computer can read or change the sign-in for your family in `{}` — make it private again with `chmod 600 {}`; if somebody may have seen it, delete the file, and the next start makes a new sign-in | andere Benutzer dieses Computers können die Anmeldedaten deiner Familie in `{}` lesen oder ändern — mach die Datei mit `chmod 600 {}` wieder privat; wenn jemand sie gesehen haben könnte, lösche die Datei, und der nächste Start erstellt neue Anmeldedaten |
| … the file is damaged | ailenin `{}` dosyasındaki giriş bilgileri bozulmuş — dosyanın saklanan bir kopyasını geri koy ya da dosyayı sil: bir sonraki açılış yeni giriş bilgileri oluşturur, ailen de o zaman onları kullanır | the sign-in for your family in `{}` is damaged — put a saved copy back, or delete the file: the next start makes a new sign-in, which your family then needs | die Anmeldedaten deiner Familie in `{}` sind beschädigt — leg eine gesicherte Kopie zurück oder lösche die Datei: Der nächste Start erstellt neue Anmeldedaten, die deine Familie dann braucht |
| … there is no password | bu bilgisayar ailen için bir şifre üretemedi ({}) | this computer could not make up a password for your family ({}) | dieser Computer konnte sich kein Passwort für deine Familie ausdenken ({}) |
| List of who is signed in: the file cannot be read | evinin sayfasına kimlerin giriş yaptığını gösteren liste, `{}`, okunamıyor ({}) — dosyayı cave-home'un okuyabileceği hâle getir ya da sil: o zaman herkes bir kez daha giriş yapar | the list of who is signed in to your home, `{}`, cannot be read ({}) — make the file readable for cave-home, or delete it: everybody then signs in once more | die Liste, wer auf der Seite deines Zuhauses angemeldet ist, `{}`, kann nicht gelesen werden ({}) — mach die Datei für cave-home lesbar oder lösche sie: Dann melden sich alle noch einmal an |
| … the file is damaged | evinin sayfasına kimlerin giriş yaptığını gösteren liste, `{}`, bozulmuş: herkesin bir kez daha giriş yapması gerekiyor | the list of who is signed in to your home, `{}`, is damaged: everybody has to sign in once more | die Liste, wer auf der Seite deines Zuhauses angemeldet ist, `{}`, ist beschädigt: Alle müssen sich noch einmal anmelden |
| … the file cannot be saved | evinin sayfasına kimlerin giriş yaptığını gösteren liste, `{}`, kaydedilemiyor ({}): bir sonraki açılıştan sonra herkesin bir kez daha giriş yapması gerekebilir | the list of who is signed in to your home, `{}`, cannot be saved ({}): after the next start everybody may have to sign in once more | die Liste, wer auf der Seite deines Zuhauses angemeldet ist, `{}`, kann nicht gespeichert werden ({}): Nach dem nächsten Start müssen sich vielleicht alle noch einmal anmelden |
| … somebody signs out, and the file can neither be saved nor removed | evinin sayfasına kimlerin giriş yaptığını gösteren liste, `{}`, ne kaydedilebiliyor ne de silinebiliyor ({}): çıkış yapan herkes bir sonraki açılıştan sonra yeniden giriş yapmış olur — klasörünü cave-home'un yazabileceği hâle getir ya da dosyayı sil | the list of who is signed in to your home, `{}`, can neither be saved nor removed ({}): whoever signs out is signed in again after the next start — make its folder writable for cave-home, or delete the file | die Liste, wer auf der Seite deines Zuhauses angemeldet ist, `{}`, kann weder gespeichert noch gelöscht werden ({}): Wer sich abmeldet, ist nach dem nächsten Start wieder angemeldet — mach ihren Ordner für cave-home beschreibbar oder lösche die Datei |
| Wrong password | {} adresinden birisi evinin sayfasına giriş yapamadı: şifre yanlıştı | somebody at {} could not sign in to your home: the password was wrong | jemand mit der Adresse {} konnte sich nicht auf der Seite deines Zuhauses anmelden: Das Passwort war falsch |
| … more than once since the last line | {} adresinden birisi evinin sayfasına giriş yapamadı: şifre yanlıştı ({} kez) | somebody at {} could not sign in to your home: the password was wrong ({} times) | jemand mit der Adresse {} konnte sich nicht auf der Seite deines Zuhauses anmelden: Das Passwort war falsch ({}-mal) |
| A button on the page did not work | evinin sayfasındaki bir düğme işe yaramadı: {} | a button on the page of your home did not work: {} | ein Knopf auf der Seite deines Zuhauses hat nicht funktioniert: {} |
| No room for anybody else at the moment | şu anda evinin sayfasını başka kimse açamıyor; evin denemeye devam ediyor, bu durum geçmezse hub'ını yeniden başlat | nobody else can open the page of your home at the moment; your home keeps trying, and if this does not pass, restart your hub | im Moment kann niemand sonst die Seite deines Zuhauses öffnen; dein Zuhause versucht es weiter, und wenn das nicht vorbeigeht, starte deinen Hub neu |
| The page has another name than the home it asks for | {} sayfasındaki bir giriş ya da düğme işe yaramadı, çünkü evini {} adıyla istedi; ikisi de evinse önündeki proxy adı (`Host`) olduğu gibi iletmeli | a sign-in or a button on the page {} did nothing, because it asked for your home as {}; if both are your home, the proxy in front of it has to pass on the name (`Host`) as it is | eine Anmeldung oder ein Knopf auf der Seite {} hat nichts bewirkt, weil sie dein Zuhause als {} aufgerufen hat; wenn beides dein Zuhause ist, muss der Proxy davor den Namen (`Host`) unverändert weitergeben |
| Everybody has been signed out | {} gündür evinin sayfasını kimse açmadı, bu yüzden herkesin bir kez daha giriş yapması gerekiyor; açan olduysa hub'ının tarihini kontrol et | nobody has opened the page of your home for {} days, so everybody has to sign in once more; if somebody has, check the date on your hub | seit {} Tagen hat niemand die Seite deines Zuhauses geöffnet, darum müssen sich alle noch einmal anmelden; wenn doch, prüfe das Datum auf deinem Hub |
| The page has ended by itself | evinin sayfası artık açılamıyor ({}) — hub'ını yeniden başlat | the page of your home can no longer be opened ({}) — restart your hub | die Seite deines Zuhauses kann nicht mehr geöffnet werden ({}) — starte deinen Hub neu |

This is above the name and the password in `portal-sign-in.txt`:

```text
Evindeki kişiler için giriş bilgileri.

Evinin sayfasını bir telefonda, tablette ya da bilgisayarda aç ve bu şifreyi
gir. Ad zaten yazılı. Çizgileri yazmasan da olur, büyük harf de
kullanabilirsin. Her telefonda, tablette ve bilgisayarda bir kez giriş yapman
yeter.

Bu dosyayı kimseye gösterme. Evin onu her açılışta okur ve hiç değiştirmez.
Silersen bir sonraki açılış yeni giriş bilgileri oluşturur ve herkesin onlarla
bir kez daha giriş yapması gerekir.
```

```text
The sign-in for the people in your home.

Open the page of your home on a phone, a tablet or a computer, and type this
password. The name is there already. You can leave out the dashes, and capital
letters are fine too. Each phone, tablet or computer stays signed in.

Keep this file private. Your home reads it at every start and never changes
it. If you delete it, the next start makes a new sign-in, and everybody has
to sign in again with the new one.
```

```text
Die Anmeldedaten für die Menschen in deinem Zuhause.

Öffne die Seite deines Zuhauses auf einem Handy, einem Tablet oder einem
Computer und gib dieses Passwort ein. Der Name steht schon da. Die Striche
kannst du weglassen, und Großbuchstaben sind auch in Ordnung. Jedes Handy,
jedes Tablet und jeder Computer bleibt angemeldet.

Behalte diese Datei für dich. Dein Zuhause liest sie bei jedem Start und
ändert sie nie. Wenn du sie löschst, erstellt der nächste Start neue
Anmeldedaten, und alle müssen sich damit noch einmal anmelden.
```

## What the hub says about devices it has found

Proposed 2026-12-23, together with the finder (`crates/cave-home-finder`). The
same texts are in `src/kind.rs`, `src/notice.rs` and `src/words.rs` there; a
test compares them. `{}` is the place for a value.

What a device is called:

| Turkish | English | German |
| ------- | ------- | ------ |
| Hue köprüsü | Hue bridge | Hue Bridge |
| LED şerit | LED strip | LED-Streifen |
| ESPHome cihazı | ESPHome device | ESPHome-Gerät |
| Shelly cihazı | Shelly device | Shelly-Gerät |
| Tasmota cihazı | Tasmota device | Tasmota-Gerät |
| free@home sistemi | free@home system | free@home-Anlage |
| KNX sistemi | KNX system | KNX-Anlage |
| UniFi konsolu | UniFi console | UniFi-Konsole |
| UniFi kapı zili | UniFi doorbell | UniFi-Türklingel |
| UniFi kamerası | UniFi camera | UniFi-Kamera |
| UniFi ağ cihazı | UniFi network device | UniFi-Netzwerkgerät |
| Zigbee çubuğu | Zigbee stick | Zigbee-Stick |
| Zigbee ya da Thread çubuğu | stick for Zigbee or Thread | Stick für Zigbee oder Thread |
| Thread çubuğu | Thread stick | Thread-Stick |
| Z-Wave çubuğu | Z-Wave stick | Z-Wave-Stick |
| Sonos hoparlörü | Sonos speaker | Sonos-Lautsprecher |
| Chromecast ya da hoparlör | Chromecast or speaker | Chromecast oder Lautsprecher |
| modem | router | Router |
| yeni Matter cihazı | new Matter device | neues Matter-Gerät |
| Apple Home cihazı | device for Apple Home | Gerät für Apple Home |
| Matter cihazı | Matter device | Matter-Gerät |
| AirPlay'li televizyon ya da hoparlör | TV or speaker with AirPlay | Fernseher oder Lautsprecher mit AirPlay |
| yazıcı | printer | Drucker |
| USB çubuğu | USB stick | USB-Stick |

What to do with it, behind what it is and where:

| Turkish | English | German |
| ------- | ------- | ------ |
| evine eklemek için hub'ında `{}` yaz | to take it in, type `{}` on your hub | gib auf deinem Hub `{}` ein, um es aufzunehmen |
| evine eklemek için hub'ındaki configuration.yaml dosyasına `{}` yaz ve hub'ını yeniden başlat | to take it in, write `{}` into configuration.yaml on your hub, and start your hub again | schreib `{}` in die Datei configuration.yaml auf deinem Hub und starte ihn neu, um es aufzunehmen |
| evine eklemek için hub'ındaki configuration.yaml dosyasına `{}` yaz, KEY yerine cihazın ayarlarındaki anahtarı koy ve hub'ını yeniden başlat | to take it in, write `{}` into configuration.yaml on your hub, with the key from the settings of the device in place of KEY, and start your hub again | schreib `{}` in die Datei configuration.yaml auf deinem Hub, mit dem Schlüssel aus den Einstellungen des Geräts anstelle von KEY, und starte ihn neu, um es aufzunehmen |
| evine eklemek için {} adresindeki ayarlarını aç ve oraya hub'ını gir | to take it in, open its settings at {} and enter your hub there | öffne seine Einstellungen unter {} und trage dort deinen Hub ein, um es aufzunehmen |
| evine eklemek için yapman gerekenler {} sayfasında yazıyor | to take it in, do what stands in {} | was zu tun ist, um es aufzunehmen, steht in {} |
| hub'ın onu henüz ekleyemiyor — neler yapabildiği {} sayfasında yazıyor | your hub cannot take it in yet — {} says what it can | dein Hub kann es noch nicht aufnehmen — was er kann, steht in {} |
| yapılacak bir şey yok: hub'ın onu yalnızca görüyor | there is nothing to do: your hub only sees it | es ist nichts zu tun: dein Hub sieht es nur |
| zaten evinde | it is in your home already | es ist schon in deinem Zuhause |
| onu istemedin | you did not want it | du wolltest es nicht |

What is in the way:

| Turkish | English | German |
| ------- | ------- | ------ |
| evindeki cihazların listesi, `{}`, okunamıyor ({}) — dosyayı cave-home'un okuyabileceği hâle getir | the list of the devices in your home, `{}`, cannot be read ({}) — make the file readable for cave-home | die Liste der Geräte in deinem Zuhause, `{}`, kann nicht gelesen werden ({}) — mach die Datei für cave-home lesbar |
| evindeki cihazların listesi, `{}`, bozulmuş — hub'ını yeniden başlat, yenisini oluşturur | the list of the devices in your home, `{}`, is damaged — start your hub again, and it makes a new one | die Liste der Geräte in deinem Zuhause, `{}`, ist beschädigt — starte deinen Hub neu, dann legt er eine neue an |
| evindeki cihazların listesi, `{}`, kaydedilemiyor ({}): bir sonraki açılıştan sonra hub'ın istemediğin cihazları yeniden sorabilir | the list of the devices in your home, `{}`, cannot be saved ({}): after the next start your hub may ask again about devices you did not want | die Liste der Geräte in deinem Zuhause, `{}`, kann nicht gespeichert werden ({}): Nach dem nächsten Start fragt dein Hub vielleicht noch einmal nach Geräten, die du nicht wolltest |
| bu cihaz artık yok | this device is not there any more | dieses Gerät ist nicht mehr da |
| hub'ın şu anda cihaz aramıyor — hub'ını yeniden başlat | your hub is not looking for devices at the moment — restart your hub | dein Hub sucht gerade nicht nach Geräten — starte deinen Hub neu |
| hub'ın ev ağına bağlı değil, bu yüzden cihaz bulamıyor — kablosunu ya da Wi-Fi bağlantısını kontrol et | your hub is not connected to your home network, so it cannot find any devices — check its cable or its Wi-Fi | dein Hub ist nicht mit deinem Heimnetz verbunden und kann deshalb keine Geräte finden — prüfe sein Kabel oder sein WLAN |
| hub'ın ev ağını göremiyor ({}), bu yüzden cihaz bulamıyor; denemeye devam ediyor | your hub cannot see your home network ({}), so it does not find any devices; it keeps trying | dein Hub kann dein Heimnetz nicht sehen ({}) und findet deshalb keine Geräte; er versucht es weiter |
| hub'ın her yeni cihazı fark etmeyebilir ({}: {}) — üzerindeki başka bir program buna engel olabilir; hub'ın denemeye devam ediyor | your hub may not notice every new device ({}: {}) — another program on it may be in the way; your hub keeps trying | dein Hub bemerkt vielleicht nicht jedes neue Gerät ({}: {}) — vielleicht ist ein anderes Programm darauf im Weg; dein Hub versucht es weiter |
| ağında hub'ının gösterebileceğinden fazla cihaz var; bazıları listede yok | there are more devices in your network than your hub can show; some are missing in the list | in deinem Netzwerk sind mehr Geräte, als dein Hub zeigen kann; einige fehlen in der Liste |

## Error-message style

Every user-visible error must:

1. Name the symptom in a home-world term.
2. Suggest a concrete next step the user can try.
3. Avoid jargon the user did not produce.

Examples:

| ✅ Acceptable                                                  | ❌ Unacceptable                                                       |
| -------------------------------------------------------------- | --------------------------------------------------------------------- |
| "Hub'ın internete bağlanamadı. Wi-Fi şifreni kontrol et."     | "DNS resolution failed for upstream A record (NXDOMAIN)."             |
| "Cihaz 5 dakikadır cevap vermiyor. Pili değişebilir mi?"      | "Zigbee router lqi=12, last-seen 312s ago, retries=0."                |
| "Eklenti bir sorun yaşadı — yeniden başlatıyoruz."             | "CrashLoopBackOff: container 'frigate-detector' restart count = 7."   |

## Locales (i18n mandate, M1)

- **Turkish (`tr-TR`)** — primary developer locale; vocabulary
  examples in this document are TR-anchored.
- **English (`en-US`)** — required from M1 for the OSS launch.
- **German (`de-DE`)** — required from M1; Burak's home (Iphofen
  / Germany) is mixed-language, and the headline persona is
  intolerant of an English-only first release in DE-speaking
  households.

Future locales (FR, ES, NL, …) follow community demand and the
same normative table.

## How to update this file

1. Identify the new technical concept that needs UI surfacing
   (or hiding).
2. Add a row to the **Translation matrix** with:
   - Technical concept.
   - Home-world rendering, or `*(invisible)*` + an outcome
     statement that the UI does show instead.
3. If a new home-world term is introduced, add its `tr-TR /
   en-US / de-DE` triplet to the locale catalogues.
4. Land all three with a single PR. Reviewers reject any
   half-translated rows.

# Hoodmin JSON yönetim API'si

Bu, Hoodmin'in bağımsız API'sidir. Kapalı kaynak Console'un özel API sözleşmesinin kopyası değildir. VpnHood sunucularının kullandığı `/api/agent/` ve `/api/tower/` yolları ayrı ve VpnHood uyumludur.

## Kimlik ve yetki

Yönetici, **Panel kullanıcıları → Botlar ve API anahtarları** bölümünde bir bot oluşturur. Rol ve 1–365 günlük süre açıkça seçilir; anahtar yalnız oluşturulunca gösterilir. Veritabanında SHA-256 özeti tutulur. İptal veya süre sonu sonraki istekte geçerlidir. Botun parolayla tarayıcı oturumu açması mümkün değildir.

Bot istek başlığı `Authorization: Bearer <bot-anahtarı>`, JSON gövdelerde `Content-Type: application/json`. Anahtarı URL'ye koymayın. API kökü `/api/manage`.

| Rol | Yetki |
|---|---|
| owner / Sahip | İnsan üye; yönetici yetkileri ve sahip ataması. Son etkin sahip korunur. Bot olamaz. |
| admin / Yönetici | Proje, ekip, botlar ve tüm yönetim işlemleri; sahip rolünü değiştiremez. |
| operator / Operatör | Sunucu, grup, sertifika, kurulum, profiller, erişim ve oturum yönetimi; sunucu silemez, ekip/bot yönetemez. |
| token_writer / Erişim anahtarı yazarı | Erişim anahtarı/profili/kodu, anahtar indirme ve VPN oturumlarını kapatma; sunucu ayarını değiştiremez. |
| viewer / Salt okunur | Liste, durum ve korunmuş gelişmiş ayarlar; erişim sırrını indiremez, değişiklik yapamaz. |

İlk `owner` hesabı yeni kurulumda `hoodmin-cli owner-init` komutuyla oluşturulur. Botun rolünü değiştirmek için yeni bot oluşturup eskisini iptal edin.

Çerezle giriş yapan tarayıcı CSRF ve Origin denetiminden geçer. API doğrulanmış bot Bearer kimliğini veya insan hesabının güvenli oturum çerezini kabul eder; yanlış Bearer varsa çereze geri düşmez. İnsan oturumunda JSON yazma gövdesine `csrf` ve isteğe doğru `Origin` başlığı eklenir. Bot yanıtları önbelleğe alınmaz; her istek kiracı politikası ve güncel rolle denetlenir.

## Okuma

`GET /servers`, `/tokens`, `/sessions`, `/farms`, `/profiles`, `/server-profiles`, `/users`, `/bots` listeleri `{items, page, hasMore}` döndürür. Sayfa sıfırdan başlar; `?p=1` sonraki 100 kaydı ister. Kullanıcı ve bot listesi yönetici ister. Sunucu şifreli yapılandırması, token secret, oturum anahtarı ve bot özeti liste yanıtlarına girmez.

- `GET /servers/{id}/configuration`: `base_code`, düzenlenebilir `settings`, uygulama `status`.
- `GET /servers/{id}/credential`: sunucu bağlantı kimliği yenilemesi için güncel `confirmation`; operatör yetkisi gerekir.
- `GET /servers/{id}/installation`: sunucuya özel `settings`, Linux/Windows `commands` ve `jobs`; operatör yetkisi gerekir. Mevcut agent kimliğini korur. Yanıt sır içerir.
- `GET /servers/{id}/certificates`: sertifika satırları; geçerlilik zamanı UTC RFC3339 biçimindedir. Arayüz bunu yerel saate çevirir.
- `GET /servers/{id}/remove`: silme onayı için `id`, `name`; sahip/yönetici yetkisi gerekir.
- `GET /tokens/{id}/key`: `{value: "vh://..."}`; anahtar yazma yetkisi gerekir.
- `GET /tokens/{id}/download`: metin dosyası; anahtar yazma yetkisi gerekir.
- `GET /install-jobs/{id}`: `status`, çevrilmiş `label`, sırları gizlenmiş `log`.

## Yazma

POST işlemleri paneldeki aynı işlevleri, kilitleri, denetim kaydını ve doğrulamayı kullanır. `csrf` alanı bot gövdesinde gerekmez; insan oturumunda zorunludur. Yönetim yolları JSON döndürür; dosya indirme yolları içerik türünü korur. UUID'ler yalnız botun kiracısında çözülür; başka kiracının kaydı 404 olur. Genel başarısızlıklar JSON `error` ve uygun HTTP durumudur. Gövde tür/boyut hataları Axum'un 400/413/422 durumlarını kullanır.

| POST yolu | Gerekli veya anlamlı alanlar |
|---|---|
| `/servers` | `name`, `host`, `port`, `farm` (boş metin veya kendi grup UUID'si); yanıt `id`, bağlantı `settings` ve Linux/Windows `commands` |
| `/servers/{id}` | `name`, `farm`, `paused`; isteğe bağlı `host`, `port` |
| `/servers/{id}/remove` | `name` güncel sunucu adıyla tam eşleşmeli, `confirmed:true`; sahip/yönetici gerekir. Sunucu ve bağlı VPN kayıtlarını siler; denetim kaydı korunur. Etkin kurulum/ACME işi veya bağlı harici yayım varsa 409. |
| `/servers/{id}/configuration` | `base_code`, `settings`, `confirmed:true` |
| `/servers/{id}/routing` | `base_code`, `policy`, `advertisement`, `confirmed:true` |
| `/servers/{id}/certificates` | `base_code`, `pfx` Base64, `password`, `tls_name`, `make_default`, `confirmed:true` |
| `/servers/{id}/challenge` | `token`, `key_authorization`, `confirmed:true` |
| `/servers/{id}/publish` | boş nesne |
| `/servers/{id}/credential` | `confirmation`, `confirmed:true`; kimlik yenilenince hedef ayarı da güncellenmeli |
| `/servers/{id}/installation` | `host`, `port`, `username`, `fingerprint`, `password` **veya** `private_key`; gerekirse `sudo_password`, eski kayıtta `credential`; `confirmed:true` |
| `/farms` | `name` |
| `/farms/{id}/publication` | `version`, `confirmed:true`; grup anahtarları için adres yenilemeyi açar |
| `/farms/{id}/certificates` | `base_code` = grup `version`, `pfx` Base64, `password`, `tls_name`, `make_default`, `confirmed:true`; mevcut/yeni üyelere ortak PFX dağıtır |
| `/tokens` | `server`, `name`, `count` 1–100, `max_clients` 0–10000, `max_gib`, isteğe bağlı `profile`, RFC3339 `expires`; yanıt `keys:[{id,name,key}]` |
| `/tokens/bulk` | boşlukla ayrılmış `ids`, `action` revoke/enable/quota/expiry/delete (`delete` için `confirmed:true`); işlemine göre `max_gib`, `max_clients`, `expires` |
| `/tokens/{id}/policy` | `policy`, `confirmed:true`; etkin oturumları kapatır |
| `/tokens/{id}/details` | `name`, `group_name`, `description`, `customer_id`, `order_id`, `support_id` |
| `/tokens/{id}/access-code` | `confirmed:true`; yanıt `value` |
| `/sessions/{id}/close` | boş nesne |
| `/profiles` | `name`, `policy` |
| `/profiles/{id}` | `name`, `policy`, `apply_existing`; Public/Private türü sonradan değişmez |
| `/server-profiles` | `name`, `settings`, `management` |
| `/server-profiles/{id}` | `name`, `settings`, `management`, `version` |
| `/server-profiles/{id}/apply` | `version`, boşlukla ayrılmış `servers`, `confirmed:true` |
| `/users` | `email`, 16–128 bayt `password`, `role`; yönetici gerekir |
| `/users/{id}` | `role`, `active`; sahip koruması uygulanır |
| `/tenant` | `name`; yönetici gerekir |
| `/integrations` | `confirmed:true`; ödül doğrulama sırrını oluşturur/yeniler; yönetici gerekir |
| `/bots` | `name`, `role`, `lifetime_days`, `confirmed:true`; yönetici gerekir |
| `/bots/{id}/revoke` | `confirmed:true`; yönetici gerekir |

`settings`, `policy`, `management`, `advertisement` doğrudan JSON nesnesi veya JSON içeren metin olabilir. Alan adları kaynak sözleşmesiyle aynı olduğundan gelişmiş ayarlarda `Session`, `Tracking`, `NetFilter` büyük harfle yazılır. Miktarlar erişim politikasında bayt/Mbps/saniye; basit anahtar formunun `max_gib` değeri GiB'dir.

Kaynak değiştiren işlemler 202 `{status:"accepted", location:...}` döndürebilir. Bu, veritabanına kayıt onayıdır; VPN sunucusunda uygulanmış olduğunun kanıtı değildir. Yapılandırma `status.configCode` ve dinleyici sonuçlarıyla, SSH işi kendi durum yoluyla takip edilir. Anahtar/kimlik üreten işlemler 200 ile tek seferlik sırları döndürür. Eski yapılandırma veya sunucu profil sürümü 409 olur.

Sunucu yapılandırması, sertifika, kurulum, bot yetkisi ve kimlik yenileme işlemlerinde açık `confirmed:true` veya güncel kimlik yenileme kanıtı gerekir. Rol değişikliği, kurulum ve bağlantı kimliği yenileme otomasyonunda bu sonuçları işletmen değerlendirmelidir; sunucu kaydı silme veya genel kabuk komutu API'si yoktur.

## Harici adres yayımı

Grup yayım hedeflerinin listeleme/oluşturma, tekli/toplu çalıştırma, sürümlü düzenleme ve kaldırma uçları vardır. Liste sırları içermez; hedef ayarı yönetici, yayımlama operatör yetkisi ister. [Yollar ve istek alanları](harici-adres-yayimi.md#api).

Grup sunucu profili ataması ve otomatik güncellemeler: [sözleşme ve sınırlar](grup-sunucu-profili.md).

Sunucu AutoSign yönetimi: [GET/POST alanları ve CA onayı](autosign.md).

## İnsan oturumu ve CLI

`GET /api/manage/login`, giriş CSRF değerini ve giriş çerezini verir. `POST /api/manage/login`, aynı Origin ve CSRF kurallarıyla `email`, `password`, `csrf` kabul eder; oturum çerezini döndürür. `GET /api/manage/me` kimlik/rol/kiracı ve oturum CSRF bilgisidir. `POST /api/manage/logout` oturumu kapatır; `POST /api/manage/password` mevcut parolayla yeni parolayı kaydeder ve açık oturumları kapatır.

Arayüz veri kümeleri `/views/{page}` altındadır. Canlı olay akışı `/api/manage/events` altındadır. Ek okuma yolları: `/dashboard`, `/views/audit`, `/views/account`, `/reports?hours=24`, `/usage.csv`; sunucuda `/servers/{id}/routing`, `/certificates`, `/installation` GET yolları ayar/sertifika/iş metaverisi döndürür. CSV ve anahtar indirme metin/dosya yanıtıdır; diğerleri JSON için `Accept: application/json` kullanır. Görüntülenen kaynakların kiracı/rol sınırları web ile aynıdır.

`hoodmin-cli api login|get|post|logout` bu sözleşmeyi kullanır. İnsan isteklerine CSRF/Origin otomatik eklenir; onay/sürüm kanıtları kendiliğinden üretilmez. [CLI kılavuzu](cli.md).

## Bildirimler ve statik arayüz şeması

`GET /schema`, düzenlenebilir sunucu alan kataloğunu ve yeni profil varsayılanlarını verir. `GET /me` ayrıca `tenant_name` döndürür. Statik arayüz bütün yönetim işlemlerinde bu API'yi kullanır.

`GET /notifications`, `POST /notifications/{UUID}` ve `POST /notifications/{UUID}/test` yönetici yetkisi ister. Hedef sırları okuma yanıtına girmez; sürüm ve onay kuralları uygulanır. [Hedef biçimleri ve gönderim kuralları](isletim-politikalari.md#cliapi-ile-bildirimler).

## Kayıt kaldırma

`POST /{resource}/{id}/remove` gövdesi: `name` tam kayıt adı, `confirmed:true`, insan oturumunda `csrf`. Desteklenen kaynaklar: `tokens`, `profiles`, `server-profiles`, `farms`, `users`, `bots`, `notifications`. Kullanıcı için `name` e-postadır. `server-profiles`, `farms` ve `notifications` ayrıca güncel `version` ister. Kullanıcı/bot ve bildirim silme yönetici; grup/sunucu profili operatör; anahtar/erişim profili token_writer veya üstü gerektirir. Bağlı grup, devam eden gönderim veya değişmiş sürüm 409 döndürür. Sunucu silme kendi `/servers/{id}/remove` uç noktasını kullanır.

- `POST /tokens/{id}/access-codes/clear`: `confirmed:true`; mevcut tüm kodları iptal eder. Liste yanıtındaki `access_code_count` kod sayısıdır; özetler veya eski kodlar dönmez.
- `POST /{servers|farms}/{id}/certificates/remove`: `base_code`, `name` TLS adı, `fingerprint` SHA-256, `confirmed:true`. Sunucuda varsayılan/son sertifika korunur; grupta yalnız dağıtım kaydı kaldırılır.
- `POST /integrations/remove`: `confirmed:true`; ödüllü reklam doğrulama kimliğini kaldırır.

## Hesap doğrulama

İnsan girişindeki `/login` gövdesi isteğe bağlı `code` kabul eder. TOTP etkin ve kod yoksa `mfa_required:true` döner, oturum açılmaz. `code` güncel TOTP veya tek kullanımlık kurtarma kodudur.

- `GET /account/security`: TOTP durumu, kalan kurtarma sayısı ve kendi geçiş anahtarları.
- `POST /account/security/totp/setup`: mevcut `password`; TOTP zaten açıksa reddedilir. Kurulum sırrı, otpauth URI ve QR SVG yalnız bu adımda döner.
- `POST /account/security/totp/enable`: aynı panel oturumundan `code`; beş dakikalık kurulum doğrulanınca `recovery_codes` döner.
- `POST /account/security/totp/disable`: `password`, `code`, `confirmed:true`.
- `POST /account/security/totp/recovery`: `password`, `code`, `confirmed:true`; önceki kodları geçersiz kılar, yeni `recovery_codes` döner.
- `POST /account/security/totp/cancel`: `password`; bekleyen kurulumu kaldırır.
- `POST /account/security/passkeys/start`: `name`, `password`, etkin TOTP için `code`; `challenge_id` ve tarayıcı `options` döner.
- `POST /account/security/passkeys/finish`: `challenge_id`, tarayıcı `credential` yanıtı.
- `POST /account/security/passkeys/{id}/remove`: `password`, etkin TOTP için `code`, `confirmed:true`.
- `POST /login/passkey/start`: `email` ve `/login` GET ile alınan giriş `csrf`; `challenge_id`, `options` döner.
- `POST /login/passkey/finish`: aynı giriş `csrf`, `challenge_id`, tarayıcı `credential`; geçerli ve kullanıcı doğrulamalı imzada normal panel oturumu açar.

Oturumlu güvenlik yazmalarında mevcut oturum CSRF değeri ve Origin gerekir; botlar bu uçları kullanamaz. WebAuthn state istemciden kabul edilmez; sunucudaki tek kullanımlık kayıt, origin/RP ve auth_version kontrol edilir. [İşletim kılavuzu](hesap-guvenligi.md).

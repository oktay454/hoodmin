# hoodmin-cli

`hoodmin-cli`, Rust ile yazılmış kurulum, bakım ve VPN yönetim aracıdır. Hizmet `hoodmin`, araç `hoodmin-cli` olarak çalışır. Ayrı Python/Bash yönetim yardımcıları gerekmez. CLI yardımını veritabanı yapılandırılmadan da açabilirsiniz:

```bash
hoodmin-cli --help
hoodmin-cli config --help
hoodmin-cli database --help
hoodmin-cli api --help
hoodmin-cli backup --help
hoodmin-cli upgrade --help
```

## Kurulum ve yerel bakım

**Yerel PostgreSQL için** [kurulum kılavuzundaki](uretim-kurulumu.md) sırayla (uzak seçenek aşağıdadır):

```bash
hoodmin-cli config set --database-url-file /root/hoodmin-db.url --public-origin https://hoodmin.example.com
hoodmin-cli config show
hoodmin-cli database init --local
hoodmin-cli owner-init --email vpn@example.com
hoodmin-cli service enable
hoodmin-cli service start
```

Uzak PostgreSQL için yukarıdaki `database init --local` adımı yerine **iki komutu da**, `owner-init` ve hizmet başlangıcından önce çalıştırın:

```bash
hoodmin-cli database init --admin-url-file /root/hoodmin-db-admin.url
hoodmin-cli upgrade --configure
```

Bağlantıların [içeriği ve izinleri kurulum kılavuzundadır](uretim-kurulumu.md#31-bağlantı-dosyalarını-hazırlama). Uygulama dosyası `hoodmin` kullanıcısıyla `/hoodmin`, ilk kurulum yönetici dosyası `postgres` kullanıcısıyla `/postgres`, `/etc/hoodmin/upgrade.json` içindeki `admin_url` ise `postgres` kullanıcısıyla `/hoodmin` hedefler. Yükseltme yönetici bağlantısını tanımlamamak `needs_admin` durumuna yol açar; veritabanını sıfırlamak gerekmez.

`database check` uygulama rolü ve şemayla bağlantıyı kontrol eder. Yerel ve uzak kurulumda bu kontrolü hizmet hesabıyla çalıştırın:

```bash
runuser -u hoodmin -- hoodmin-cli database check
```

Yapılandırma varsayılan `/etc/hoodmin/hoodmin.json` dosyasındadır; `--config DOSYA` ile değişir. `config show` bağlantı parolasını gizler. `config set`, veritabanı henüz hazır olmadan ayarı kaydedebilir; URL dosyasının içeriğini yapılandırmaya kopyalar. Kaynak URL dosyasını düzenlemek tek başına uygulama bağlantısını değiştirmez. Hizmet hazır olana kadar tarayıcı basit bir durum sayfası gösterir. Başlangıçtan sonra `hoodmin-cli upgrade --status` çıktısının `ready` olduğunu ve HTTPS `/readyz` yanıtını kontrol edin.

`service start|stop|restart|status|enable|disable` yerel systemd hizmetini yönetir. Değişiklikler root gerektirir.

Ayrı Nginx kapsayıcısı için dinleme adresi ve güvenilir vekil IP'si veya CIDR ağı kaydedilebilir. Örnek IP'leri kendi adreslerinizle değiştirin:

```bash
hoodmin-cli config set --database-url-file /root/hoodmin-db.url --public-origin https://hoodmin.example.com --listen 192.0.2.20:3080 --trusted-proxy 192.0.2.10
systemctl restart hoodmin.service
```

`--trusted-proxy 10.0.3.0/24` veya `--trusted-proxy 2001:db8::/64` ile ağ tanımlanabilir; seçenek birden çok kez verilebilir ve tekil IP'lerle birlikte kullanılabilir. Belirtilmezse mevcut liste korunur; `--clear-trusted-proxies` listeyi temizler. Boş listeyle ağ üzerinde dinlenebilir; listede olmayan bağlantılar da kabul edilir, ancak istemci IP başlıklarına güvenilmez. Yerel loopback bağlantıları güvenilir kabul edilir. `config show` bu listeyi de gösterir. Dinleme ve vekil değişiklikleri yeniden başlatma gerektirir. [Nginx yerleşimi](web-sunumu.md).

## Otomatik yükseltme

```bash
hoodmin-cli upgrade --status
hoodmin-cli upgrade --configure
systemctl restart hoodmin-upgrade.service
```

`upgrade` tek deneme, `upgrade --watch` tamamlanana kadar yeniden deneme yapar. Koordinatör root gerektirir. `--request` yeni kontrol isteği kaydeder; `--wait SANIYE` elle tanılama için en fazla 60 saniye durum bekler; paket kurulumu bu seçeneği kullanmaz. Geçici ertelemede sıfır, kalıcı hata durumunda sıfırdan farklı çıkış kodu verir. `--status` güvenli durum bilgisini JSON olarak yazar. Normalde paketin ve systemd'nin yönettiği bu işlemleri elle çağırmak gerekmez.

Yükseltme yönetici bağlantısı, root sahipliğinde 0600 `/etc/hoodmin/upgrade.json` dosyasının `admin_url` alanındadır; uygulamayla **aynı sunucu ve hedef veritabanına** bağlanmalıdır. `upgrade --configure` bu ayarı doğrulayıp kaydeder. İsterseniz `upgrade --configure --admin-url-file /root/YONETICI.url` ile mevcut bir URL dosyasının içeriğini bir kez içe aktarabilirsiniz; sonraki çalışmalarda kaynak dosya okunmaz. Yerel sokette `admin_url` değeri `null` kalır. Şema komutları Rust PostgreSQL sürücüsüyle çalışır; `psql` çağrılmaz. Yedek dökümü için gereken `pg_dump`, `postgresql-client` paket bağımlılığıyla kurulur. [Zaman aşımları, kilitler ve kurtarma](yukseltme.md).

## Web işlemlerini API üzerinden çalıştırma

CLI yönetim isteklerini **aynı sunucu işlevlerine** yollar. Kiracı, rol, onay, sürüm ve denetim kaydı kuralları web arayüzündeki gibidir. CLI bir rol yükseltme yolu değildir.

İnsan hesabı için parolayı 0600 özel dosyaya yazın:

```bash
hoodmin-cli api --origin https://hoodmin.example.com login --email vpn@example.com --password-file /OZEL_YOL/parola.txt
hoodmin-cli api whoami
hoodmin-cli api get /servers
hoodmin-cli api get /dashboard
hoodmin-cli api get /views/audit
hoodmin-cli api get /reports?hours=24
```

Oturum varsayılan `$HOME/.config/hoodmin/session.json` içinde 0600 izinle saklanır. Ayrı hesap/alan adı için `--session-file DOSYA` kullanın. Oturum başka bir adrese gönderilmez. Yazma isteklerinde CLI, Origin ve CSRF değerlerini otomatik ekler. Parola değişimi ve oturum süresi sonu tekrar giriş gerektirir.

Bot için panelden uygun rol/süreyle oluşturulan anahtarı 0600 dosyada tutun:

```bash
hoodmin-cli api --origin https://hoodmin.example.com --token-file /OZEL_YOL/bot.txt get /servers
```

Botlar yalnız verilen rolün işlemlerini yapar; sahip rolü alamaz. İnsan hesabının sahip işlemleri kendi doğrulanmış oturumuyla kullanılabilir.

### JSON değişikliği gönderme

Örneğin `/root/sunucu.json`:

```json
{
	"name": "VPN İstanbul",
	"host": "vpn.example.com",
	"port": 443,
	"farm": ""
}
```

```bash
hoodmin-cli api post /servers --data-file /root/sunucu.json --output /root/sunucu-baglantisi.json
```

`--output` yeni 0600 dosya oluşturur; var olan dosyanın üzerine yazmaz. Oluşturma yanıtı sunucuya ait sırlar içerebilir. `--output` kullanılmazsa yanıt standart çıktıya gider; sır içeren yanıtları günlük veya herkese açık terminale yönlendirmeyin.

Gerekli `confirmed:true`, `version`, `base_code` veya kimlik yenileme kanıtı JSON dosyasında açıkça verilmelidir. CLI bunları kendiliğinden onaylamaz. Hedef yollar ve alanlar [API başvurusunda](yonetim-api.md) bulunur. Anahtarlar, profiller, gruplar, PFX, AutoSign, harici yayım, ekip/botlar ve oturum işlemleri aynı `api get/post` düzenini kullanır.

CSV veya anahtar dosyası:

```bash
hoodmin-cli api get /usage.csv --output /root/kullanim.csv
hoodmin-cli api get /tokens/ANAHTAR_UUID/download --output /root/erisim.vh
hoodmin-cli api logout
```

## Yedekleme

```bash
hoodmin-cli backup create
hoodmin-cli backup export
```

Yerel sokette yönetici dökümü yerel `postgres` hesabından alınır. Uzak sunucuda uygulama rolü RLS atlayamadığı için `--admin-url-file` ile **uygulamanın veritabanını hedefleyen** yedek yetkili bağlantı verilmelidir. `pg_dump` paket bağımlılığıyla kurulur; şifreli dışa aktarım için `age` ayrıca gerekir. CLI komutları kendileri paket kurmaz. [Yedekleme ve kurtarma](yedekleme.md).

`backup pull`, sabit SSH komutuyla sınırlandırılmış bir hesaptan şifreli dosyayı alır; sunucu parmak izi ve kimlik dosyası açıkça verilir. `--help` seçenekleri gösterir.

## Düşük seviyeli komutlar

`create-account`, `register-server`, `create-token` ve `revoke-token` komutları da aynı Rust CLI'dedir. Bunlar yerel/veritabanı düzeyindeki güvenilir işletmen araçlarıdır. Günlük ekip otomasyonu için web ile aynı yetki denetimini kullanan `api` komutlarını tercih edin. Sistem hesabı ve ana anahtara erişim, panel üye yetkisinden farklı bir işletmen yetkisidir.

## Anahtarlar, saklama ve bildirimler

`keys status`, `keys rotate --confirmed`, `backup policy [--file DOSYA]` ve `backup prune [--apply]` root işletim komutlarıdır. Anahtar döndürmeden önce doğrulanmış bağımsız yedek alın. Bildirim kanalları web ile aynı `/notifications` API yollarıyla yönetilir. Alanlar, kesinti davranışı ve sınırlar: [işletim politikaları](isletim-politikalari.md).

## Statik arayüz sunumu

```bash
hoodmin-cli config web --serve-static true
hoodmin-cli config web --serve-static false
hoodmin-cli config show
```

`true` Hoodmin’in `/usr/share/hoodmin/web/` dosyalarını sunmasını sağlar; `false` Nginx doğrudan sunumu içindir. Aynı makinede kopyalama gerekmez, ayrı makinede yalnız bu ağaç kopyalanır. İsteğe bağlı `--directory /MUTLAK/YOL` farklı statik kök seçer. `config set` bu tercihi korur. [Nginx yapılandırmaları](web-sunumu.md).

## İki aşamalı giriş ve kurtarma

TOTP açık insan hesabında `api login --email owner@example.com --password-file /root/password --code-file /root/code` kullanın. Kod dosyası 0600 izinli güncel TOTP veya tek kullanımlık kurtarma kodunu içerir. Kurulum anahtarı gönderilmez. Diğer güvenlik işlemleri ortak `api get/post` üzerinden yapılır; geçiş anahtarı kaydı/girişi WebAuthn destekleyen tarayıcı gerektirir.

Tüm doğrulayıcılar kaybolduğunda root, `hoodmin-cli auth-reset --email owner@example.com --confirmed` ile hesabın TOTP, kurtarma, geçiş anahtarı ve oturum verilerini kaldırabilir. Parola korunur; işlem denetim kaydına yazılır. [Hesap güvenliği](hesap-guvenligi.md).

# Hoodmin yükseltme kılavuzu

Hoodmin paket güncellemesi, yapılandırma ve veritabanı geçişlerini ayrı bir yönetici hizmetiyle tamamlar. `hoodmin.service` uygulama hesabıyla çalışır; şema veya sistem yetkisi gerektiren yükseltme işlemi yapmaz. SQL komutları Rust PostgreSQL sürücüsüyle (SQLx) gönderilir; uygulama `psql` çalıştırmaz.

## İlk hazırlık

İlk kurulumda [bağlantı, veritabanı ve sahip hesabını](uretim-kurulumu.md) açıkça hazırlayın. Otomatik yükseltme bunları kendiliğinden oluşturmaz. Uygulama rolünü süper kullanıcı veya BYPASSRLS yapmayın.

Bekleyen geçiş uygulanmadan önce tam yedek alınır. Hoodmin makinesinde yeterli disk alanı bulunmalıdır. `pg_dump` sağlayan Debian `postgresql-client` paketi Hoodmin’in zorunlu bağımlılığıdır ve APT tarafından kurulur. İstemci ana sürümü uzak veritabanı sunucusunun ana sürümünden eski olmamalıdır. PostgreSQL sunucusunun aynı makinede olması gerekmez. Araç eksikse yardımcı hizmet hata kaydeder ve geçişi uygulamaz; paket içinde bağımlılık kurulumu çalıştırılmaz. Şifreli bağımsız yedeğinizi de ayrıca saklayın; yerel yükseltme yedeği disk kaybına karşı koruma sağlamaz.

### Yerel PostgreSQL

Uygulama bağlantısı Unix soketini kullanıyorsa yardımcı hizmet yerel `postgres` hesabına geçerek eş kimliğiyle (peer authentication) bağlanır. Ek yönetici parolası gerekmez. Uygulama soket dizini, port ve veritabanı adı kullanılır.

### Uzak PostgreSQL

İlk kurulumda da bu erişim kaydedilmelidir; yalnız `database init` çalıştırmak yeterli değildir. Bağlantıların tam içeriği ve sırası [kurulum kılavuzundadır](uretim-kurulumu.md#31-bağlantı-dosyalarını-hazırlama).

Yönetici bağlantı dizesini `/etc/hoodmin/upgrade.json` içindeki `admin_url` alanına yazın. **Uygulamayla aynı sunucu, port ve uygulama veritabanını** hedeflemelidir. İlk `database init` için kullanılan `/postgres` yönetim veritabanından farklı olarak burada örneğin `/hoodmin` gerekir:

```json
{
	"admin_url": "postgresql://SEMA_YONETICISI:PAROLA@db.example.com:5432/hoodmin?sslmode=verify-full&sslrootcert=/etc/hoodmin/db-ca.crt",
	"backup_directory": "/var/backups/hoodmin-upgrade",
	"attempt_timeout_seconds": 300,
	"retry_seconds": 30
}
```

```bash
chown root:root /etc/hoodmin/upgrade.json
chmod 0600 /etc/hoodmin/upgrade.json
hoodmin-cli upgrade --configure
```

`needs_admin` görülürse `admin_url` hedefini düzeltip `systemctl restart hoodmin-upgrade.service` çalıştırın. Veritabanını sıfırlamayın; mevcut şema ve hesaplar korunabilir.

JSON dosyası normal, tek bağlantılı ve sembolik bağlantı olmayan root dosyası olmalıdır. Dizeyi komut argümanına veya kabuk geçmişine yazmayın. Yönetici rolü şema geçişleri, RLS korumalı yedek ve güvenlik tanımlayıcılı bakım işlevleri için SUPERUSER veya BYPASSRLS ve gereken DDL yetkilerini taşımalıdır. Özel CA dosyası kök hizmetin de okuyabildiği kalıcı konumda olmalıdır. `verify-full` hem CA'yı hem DNS adını doğrular; doğrulama kapatılamaz. Web hesabı `upgrade.json` dosyasını okuyamaz.

Mevcut bir URL dosyasını `hoodmin-cli upgrade --configure --admin-url-file /root/YONETICI.url` ile bir kez içe aktarabilirsiniz. Bağlantı JSON içine kopyalanır; sonrasında kaynak dosyaya ihtiyaç yoktur. Önceki sürümün `admin_url_file` ayarı da ilk yükseltme çalışmasında otomatik içe aktarılır ve JSON'dan kaldırılır. Kaynak dosyanın kaldırılmasına karar vermeden önce yeni `admin_url` ayarını ve `ready` durumunu doğrulayın.

## Paket güncellemesi ve başlangıç

```bash
apt install ./hoodmin_YENI_SURUM_amd64.deb
hoodmin-cli upgrade --status
```

1. Önceden çalışan panelin durumu kaydedilir; paket değiştirilirken panel ve eski yükseltme yardımcısı durdurulur.
2. Kurulum sonrası betiği (postinst), root yetkili `hoodmin-upgrade.service` hizmetini başlatır. Debian `policy-rc.d` hizmet başlatma politikası korunur.
3. Paket hazırlık isteğini kaydeder, hizmetleri beklemeden başlatma isteği gönderir ve kurulumunu tamamlar. Veritabanı, yedekleme, anahtar veya uygulama yapılandırması hataları paket yapılandırmasını başarısız bırakmaz. Yardımcı hizmet bekleyen işlemleri arka planda yeniden dener; durum web arayüzünde, ayrıntılar hizmet günlüğünde görünür.
4. Önceden çalışan panel yeniden başlatılır. Yönetici tarafından durdurulmuş panel açılmaz; etkinleştirme (enable) tercihi değiştirilmez.
5. Her `hoodmin.service` başlangıcı yardımcı hizmeti tekrar tetikler. İki hizmet paralel başlar; HTTP süreci hazırlık sırasında da sayfaları ve sabit dosyaları sunar. Arayüz, tema ve dil seçimi bulunan Hoodmin hazırlık ekranını gösterir; beş saniyede bir kontrol eder ve sistem hazır olduğunda normal akışa geçer. API, hazırlık tamamlanana kadar makine tarafından işlenebilen 503 JSON yanıtı verir.

Yardımcı hizmet tamamlandığında normal olarak çıkar; bu nedenle `inactive (dead)` tek başına hata değildir. Sonucu `hoodmin-cli upgrade --status` içindeki `phase` alanından okuyun. Veritabanı veya yapılandırma sorunu giderilince bekleyen hizmet otomatik dener; hemen denemek için:

```bash
systemctl restart hoodmin-upgrade.service
journalctl -u hoodmin-upgrade.service --no-pager
curl --fail --show-error https://hoodmin.example.com/readyz
```

## Durumlar ve ayarlar

| Durum (`phase`) | Anlamı |
|---|---|
| `needs_setup` | Veritabanı bağlantısı henüz yapılandırılmamış. İlk kurulum adımlarını tamamlayın. |
| `pending` / `running` | Denetim veya yükseltme sürüyor; başka yerel bakım işleminin kilidi bekleniyor olabilir. |
| `waiting_database` | Geçici bağlantı, süre aşımı veya veritabanı bakım kilidi nedeniyle yeniden denenecek. |
| `needs_admin` | `upgrade.json` içindeki uzak yönetici bağlantısı eksik veya hedefi yanlış. |
| `failed` | Hazırlık denemesi başarısız; arka planda yeniden denenir. Geçiş özeti, izin, TLS veya yedek sorununun ayrıntısını günlükten inceleyin. |
| `ready` | Bu paket sürümü, geçiş kataloğu ve bağlantı yapılandırması için yükseltme denetimi tamamlanmış. |

`ready` canlı veritabanı erişiminin sürekli garantisi değildir; `/readyz` ayrıca uygulama bağlantısını ve şemayı denetler. Sonradan oluşan bağlantı kesintisinde HTTP ayakta kalır, API erişimi durur; bağlantı gelince toparlanır.

Root sahipliğinde 0600 `/etc/hoodmin/upgrade.json`:

```json
{
	"admin_url": null,
	"backup_directory": "/var/backups/hoodmin-upgrade",
	"attempt_timeout_seconds": 300,
	"retry_seconds": 30
}
```

`admin_url` yerel sokette `null`, uzak sunucuda doğrudan yönetici bağlantı dizesidir. `attempt_timeout_seconds` yedek veya uygulama alt işleminin üst sınırıdır (1–3600 saniye). Ön bağlantı denetiminin üst sınırı 10 saniyedir; SQL bildirim süresi 240, satır/nesne kilidi beklemesi 3 saniyedir. `retry_seconds` denemeler arası bekleme süresidir (1–300 saniye). Paket betiği bu işlemlerin tamamlanmasını beklemez. Süre aşımında alt işlem ve ona bağlı `pg_dump` süreçleri sonlandırılır.

systemd koruması yazmaya yalnız `/etc/hoodmin`, `/var/lib/hoodmin`, `/var/lib/hoodmin-upgrade` ve `/var/backups` altında izin verir. Yedek dizinini `/var/backups` altında tutun. Özel anahtar/veri dizini kullanıyorsanız yardımcı hizmetin yazma kapsamını da buna göre bilinçli olarak düzenleyin. Genel bağlantı ve sır ayrıntıları web yanıtına veya durum dosyasına yazılmaz; root günlüğünde parolalar gizlenir.

## Kilit, yedek ve yarıda kalma

Aynı makinedeki yükseltme, anahtar döndürme ve yedek işlemleri ana anahtarın yanındaki işletim sistemi dosya kilidini paylaşır. İşlem ölünce kilit otomatik bırakılır; boş kilit dosyasını silmek gerekmez. Veritabanında danışma kilitleri (advisory locks), farklı bağlantıların şema ve anahtar bakımını eşgüdümler. Uygulanmış her geçişin adı ve SHA-256 özeti `_hoodmin_migrations` tablosunda tutulur; geçiş ile kayıt tek işlemde (transaction) tamamlanır.

Yükseltme yedeği; veritabanı dökümünü, ana anahtarı, yapılandırmayı, mevcut ACME/Let's Encrypt dosyalarını ve bütünlük envanterini içerir. Root'a özel dizindedir. `upgrade-provenance.json` kaynak/hedef sürümü ve şema planını tanımlar; `package-version.txt` yedek anında kurulu paketi gösterir. Paket o sırada yenilenmiş olabileceği için eski sürüm kanıtı kaynak sürüm alanıdır. Geçiş öncesinde yedeğin bütünlüğü doğrulanır ve kalıcı kontrol noktası (checkpoint) yazılır.

Kesinti sonrasında aynı şema planı, yapılandırma ve anahtar hâlâ eşleşiyorsa doğrulanmış yedek yeniden kullanılır. Tamamlanan geçişler tekrarlanmaz. Eksik yedek tamamlanmış sayılmaz; bilinmeyen, sırası bozuk veya özeti değişmiş geçişlerde API açılmaz. Yükseltme tamamlandıktan sonraki olağan yeniden başlatma yeni yedek veya tekrarlanan şema işlemi üretmez.

## Sorun giderme ve geri dönüş

`pg_dump --version` ile istemci ana sürümünü kontrol edin; PostgreSQL 18 için istemci en az 18 olmalıdır. Debian deposundaki sürüm yetersizse [resmî PGDG deposundan](https://www.postgresql.org/download/linux/debian/) uygun `postgresql-client-N` paketini Hoodmin makinesine kurun. PostgreSQL sunucusunu Hoodmin makinesine kurmanız gerekmez. Yedek hatasında `journalctl -u hoodmin-upgrade.service` çıktısında asıl pg_dump hatası, ilgili yedek dizinindeki root’a özel `pg_dump.log` dosyasında ayrıntı bulunur. Yönetici dosyasını, bağlantıyı, disk alanını veya `pg_dump` sürümünü düzelttikten sonra yardımcı hizmeti yeniden başlatın. Durum/izleme dosyalarını ve geçiş kayıtlarını silerek hatayı gizlemeyin. Yönetici dosyası ve şema kayıtlarının doğruluğundan emin olmadan `database init` ile yükseltmeyi zorlamayın.

Uygulama hazırlığı başarısız olsa da paket yapılandırması tamamlanır; sorunu giderdikten sonra `dpkg --configure -a` çalıştırmanız gerekmez. Yardımcı hizmet kendiliğinden yeniden dener. Önceki paket sürümü bir kurulumu yarıda bırakmışsa yeni paketi APT ile yüklemek paket yapılandırmasını tamamlar. Otomatik şema düşürme yoktur. Geri dönüş için [bağımsız doğrulanmış yedekten kurtarma](yedekleme.md) uygulayın; eski paketle yeni veritabanını rastgele eşleştirmeyin. Ayrı Nginx makinesinde [aynı sürümün statik ağacını](web-sunumu.md) da güncelleyin.

Hoodmin sabit dosyaları da sunacaksa `hoodmin-cli config web --serve-static true` kullanın; Nginx bütün istekleri Hoodmin’e iletebilir. Hazırlık ekranı veritabanına bağlı değildir. Ayrı Nginx statik yayımı seçildiğinde aynı hazırlık ekranını Nginx’in sunduğu dosyalar oluşturur.

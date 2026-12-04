# Debian 13 üzerinde Hoodmin kurulumu

Yeni ve ayrılmış Debian 13 amd64 ortamında root olarak çalışın. Panel için `hoodmin.example.com`, VPN makinesi için ayrı bir adres kullanın. PostgreSQL 17 aynı veya uzak makinede olabilir; Hoodmin paketi PostgreSQL sunucusunu kurmaz.

## 1. DNS ve ağ

Panel alan adı genel HTTPS ters vekiline gitmeli; bu makinede TCP 80/443 açılmalıdır. Ters vekil Hoodmin ile aynı veya ayrı makinede olabilir. Hoodmin varsayılan `127.0.0.1:3080` adresinde dinler. Ayrı kapsayıcıdaki Nginx için `listen` alanına Hoodmin'in özel IP adresini, `trusted_proxies` listesine Nginx'in kaynak IP adresini yazın; [doğrudan ayrı Nginx kurulumu](web-sunumu.md#ayrı-nginx-için-dinleme-adresi) bölümünü izleyin. VPN sunucusu panelin HTTPS adresine ulaşmalıdır. VPN istemci portlarını VPN makinesine yönlendirin.

Uzak PostgreSQL için panelden veritabanı adresine TCP erişimi gerekir. Veritabanını internete sınırsız açmayın; kendi özel ağ/güvenlik duvarı politikanıza göre panelin erişimini tanımlayın.

## 2. Paketi kurma

```bash
apt update
apt install ./hoodmin_0.6.0-5~deb13u1_amd64.deb
```

Paket `hoodmin` sistem hesabını, ana anahtar dosyasını ve boş `/etc/hoodmin/hoodmin.json` yapılandırmasını hazırlar. Hizmet kendiliğinden etkinleşmez. Elle başlattığınızda henüz yapılandırılmamış olsa bile HTTP hizmeti ayakta kalır; basit bir kullanılabilirlik mesajı gösterir.

Nginx isteğe bağlı pakettir (`Suggests`); normal APT kurulumunda otomatik kurulmaz. Nginx'i yalnız kullanılacağı makineye kurun. VPN AutoSign Hoodmin’de yerleşiktir ve Certbot gerektirmez. Panelin HTTPS sertifikası ayrı ters vekilde yönetiliyorsa o işlem için gereken araçları ters vekil makinesine kurun. PostgreSQL sunucusu yerel veya uzak olabilir; sunucu paketi zorunlu bağımlılık değildir. Zorunlu yükseltme öncesi yedek için gereken `pg_dump`, `postgresql-client` bağımlılığıyla otomatik kurulur. İstemci sürümü uzak sunucunun ana sürümünden eski olmamalıdır; farklı bir PostgreSQL ana sürümü kullanıyorsanız uygun istemciyi seçin. Şifreli dışa aktarım için `age` isteğe bağlıdır.

## 3. Bağlantı, veritabanı ve ilk hesap

### 3.1. Bağlantı dosyalarını hazırlama

Kendi kurulumunuza göre **yerel veya uzak** seçeneği izleyin. Dosyaları Hoodmin makinesinde root olarak kendi editörünüzle hazırlayın. Her dosyada tek satır bağlantı dizesi bulunmalıdır; tırnak veya `database_url=` gibi bir önek yazmayın. Parolayı komut satırı argümanına veya kabuk geçmişine koymayın. Yeni dosyaların yalnız root tarafından okunabilmesi için editörü açmadan önce:

```bash
umask 077
```

**Yerel PostgreSQL:** `/root/hoodmin-db.url` içeriği:

```text
postgresql:///hoodmin?host=/var/run/postgresql&user=hoodmin
```

`hoodmin` veritabanı adıdır. `host=/var/run/postgresql` aynı makinedeki Unix soketinin dizinidir; DNS kullanılmaz. `user=hoodmin` PostgreSQL rolüdür. Yerel eş kimlik doğrulamasında (peer authentication) sistem hesabı da `hoodmin` olur.

Yerel soket seçeneğinde iki yönetici bağlantı dosyası gerekmez:

```bash
chown root:root /root/hoodmin-db.url
chmod 0600 /root/hoodmin-db.url
```

**Uzak PostgreSQL:** aşağıdaki bağlantıları hazırlayın. `db.example.com` yerine PostgreSQL sunucunuzun DNS adını yazın. `HOODMIN_PAROLASI` uygulama rolünün, `POSTGRES_PAROLASI` PostgreSQL yönetici rolünün parolasıdır; Linux hesabının parolası değildir.

| Dosya | Kullanıcı / hedef veritabanı | Amaç |
|---|---|---|
| `/root/hoodmin-db.url` | `hoodmin` / `hoodmin` | Uygulamanın günlük bağlantısı. |
| `/root/hoodmin-db-admin.url` | `postgres` / `postgres` | İlk kurulumda uygulama veritabanını ve şemayı hazırlama. |
| `/etc/hoodmin/upgrade.json` içindeki `admin_url` | `postgres` / `hoodmin` | Otomatik yükseltmede mevcut uygulama şemasını yönetme. |

`/root/hoodmin-db.url`:

```text
postgresql://hoodmin:HOODMIN_PAROLASI@db.example.com:5432/hoodmin?sslmode=verify-full&sslrootcert=/etc/hoodmin/db-ca.crt
```

`/root/hoodmin-db-admin.url`:

```text
postgresql://postgres:POSTGRES_PAROLASI@db.example.com:5432/postgres?sslmode=verify-full&sslrootcert=/etc/hoodmin/db-ca.crt
```

`/etc/hoodmin/upgrade.json` içeriğini şu şekilde düzenleyin:

```json
{
	"admin_url": "postgresql://postgres:POSTGRES_PAROLASI@db.example.com:5432/hoodmin?sslmode=verify-full&sslrootcert=/etc/hoodmin/db-ca.crt",
	"backup_directory": "/var/backups/hoodmin-upgrade",
	"attempt_timeout_seconds": 300,
	"retry_seconds": 30
}
```

İki yönetici bağlantısının hedef veritabanı farklıdır. İlk kurulum dosyası `/postgres` üzerinden bağlanır; henüz `/hoodmin` oluşturulmamışken de çalışabilir. Yükseltme için `admin_url` ise uygulamayla aynı `/hoodmin` veritabanını hedeflemelidir. Yükseltme hizmeti bağlantıyı doğrudan bu JSON alanından alır; ayrı URL dosyası gerekmez. Yerel soket kurulumunda `admin_url` varsayılan `null` olarak kalır.

```bash
chown root:root /root/hoodmin-db.url /root/hoodmin-db-admin.url /etc/hoodmin/upgrade.json
chmod 0600 /root/hoodmin-db.url /root/hoodmin-db-admin.url /etc/hoodmin/upgrade.json
```

`upgrade.json` normal, tek bağlantılı ve sembolik bağlantı olmayan root dosyası olmalıdır. Dosyaları bu kalıcı konumlarında tutun.

`5432` port, URL'deki son `/hoodmin` veya `/postgres` hedef veritabanıdır. Paroladaki `@`, `:`, `/`, `#`, `%` gibi özel karakterleri URL kodlamasıyla (percent encoding) yazın. TCP bağlantısında `sslmode=verify-full` zorunludur: CA ve sunucu adı doğrulanır. Özel CA veya kendinden imzalı sunucu sertifikası kullanıyorsanız güvenilecek açık sertifikayı Hoodmin makinesindeki `/etc/hoodmin/db-ca.crt` dosyasına koyun; özel anahtarı kopyalamayın. Dosya root ve `hoodmin` hesabı tarafından okunabilmelidir; açık sertifika için root:root 0644 uygundur. Genel güvenilir CA için kendi güven deposunuza uygun bağlantı ayarını kullanın. DNS adı sertifikadaki adla eşleşmelidir; doğrulamayı kapatmayın.

### 3.2. Uygulama ayarını kaydetme

```bash
hoodmin-cli config set --database-url-file /root/hoodmin-db.url --public-origin https://hoodmin.example.com
hoodmin-cli config show
```

`config show` parolayı göstermez. `config set`, dosyanın içeriğini `/etc/hoodmin/hoodmin.json` yapılandırmasına kaydeder; kaynak URL dosyasını sonradan düzenlemek uygulama ayarını kendiliğinden değiştirmez. Bağlantı değişirse `config set` komutunu kendi dinleme/vekil ayarlarınızla yeniden çalıştırın. Ayrı Nginx kullanıyorsanız bu aşamada [özel IP ve güvenilir vekil ayarlarını](web-sunumu.md#ayrı-nginx-için-dinleme-adresi) da kaydedin.

Yerel rol, veritabanı adı veya uzak kullanıcı adı farklı olabilir; bağlantı dizesinde açıkça belirtin. Sistem hizmet hesabının adı `hoodmin` kalır. Ana anahtarı kurulumlar arasında rastgele değiştirmeyin.

### 3.3. Veritabanını ve yükseltme erişimini hazırlama

**Yerel seçenek:** PostgreSQL'i ayrıca kurup başlatın; bağlantı dizesinde yerel soket seçili olmalıdır:

```bash
apt install postgresql
systemctl enable --now postgresql
hoodmin-cli database init --local
```

Bu komut yerel `postgres` hesabıyla rol/veritabanı ve şemayı oluşturur. Hoodmin'in çalışması için PostgreSQL'in bu makinede olması gerekmez.

**Uzak seçenek:** hazırladığınız ilk kurulum dosyasıyla veritabanını ve şemayı oluşturun; ardından `upgrade.json` içindeki yükseltme bağlantısını doğrulayın. **Her iki komut da ilk kurulumun parçasıdır:**

```bash
hoodmin-cli database init --admin-url-file /root/hoodmin-db-admin.url
hoodmin-cli upgrade --configure
```

`database init`, yönetici yetkisiyle eksik rol/veritabanını oluşturur ve şema geçişlerini uygular. Elle rol/veritabanı oluşturmanız normalde gerekmez. Yeni rolün parolası uygulama bağlantı dizesinden alınır; var olan rolün parolası kendiliğinden değiştirilmez. Veritabanının `postgres` yönetici rolüne ait olması normaldir; uygulama rolüne yalnız gereken erişimler verilir. Şema yöneticisi, güvenlik tanımlayıcılı bakım işlevleri için SUPERUSER veya BYPASSRLS yetkisi taşımalıdır. Yönetici rolünü uygulamanın `database_url` ayarına yazmayın. Uygulama rolü süper kullanıcı/BYPASSRLS olamaz. Veritabanı hizmeti rol oluşturmayı kısıtlıyorsa yöneticiniz rol/veritabanını önceden hazırlamalı ve şema kurulumuna uygun yönetim yetkisi sağlamalıdır.

`upgrade --configure`, `/etc/hoodmin/upgrade.json` içindeki `admin_url` bağlantısının hedefini ve yapılandırmayı doğrulayıp kaydeder. Uzak yönetici bağlantısı eksik veya hedefi yanlışsa `needs_admin` durumu görülür; şema kurulmuş olsa bile API hazır olmaz. Bu durum veritabanını silmenizi gerektirmez; JSON içeriğini/izinlerini düzeltip yukarıdaki yapılandırma komutunu çalıştırın ve `systemctl restart hoodmin-upgrade.service` ile yeniden deneyin.

Şema geçişleri işlem (transaction), kilit ve SHA-256 kaydıyla izlenir; komut tekrar çalıştırılabilir. İzlenmeyen mevcut şema veya değiştirilmiş geçiş dosyası reddedilir.

Her iki seçenekten sonra uygulama hesabıyla bağlantıyı kontrol edin; başarılı olmadan sonraki adıma geçmeyin:

```bash
runuser -u hoodmin -- hoodmin-cli database check
```

### 3.4. İlk panel sahibini oluşturma

```bash
hoodmin-cli owner-init --email vpn@example.com
```

Bu komut panelde oturum açacak sahip hesabını ve çalışma alanını oluşturur; VPN erişim anahtarı oluşturmaz. İlk e-posta/rastgele parola yalnız root'a özel `/root/hoodmin-first-owner.json` dosyasına yazılır. Komut çıktısına parola basılmaz. Bilgileri yalnız güvenilir root oturumunda okuyun:

```bash
cat /root/hoodmin-first-owner.json
```

Mevcut hesap veya ilk sahip dosyası varsa işlem tekrarlanmaz. İlk girişten sonra **Hesabım** bölümünde parolayı değiştirin.

## 4. Panelin HTTPS sertifikasını alma

Bu bölüm Nginx ve panel sertifikasını aynı makinede yöneten örnek kurulum içindir. Komutları HTTPS sunumunu yapan makinede çalıştırın. Ayrı ters vekil kullanıyorsanız [ayrı makine sunum kılavuzunu](web-sunumu.md) izleyin; Hoodmin makinesinde Nginx gerekmez. Özel ağ üzerinden Nginx doğrudan Hoodmin'e bağlanır. Arka uçta ayrıca HTTPS köprüsü tercih edilirse kılavuzdaki ek Nginx kurulumu seçilebilir.

Bu örnek için gerekli isteğe bağlı araçları kurun:

```bash
apt install nginx certbot
```

Geçerli sertifikanız zaten varsa Certbot gerekmez; Nginx'i ayrıca kurup sonraki bölümde kendi sertifika yollarınızı kullanın. HTTP-01 ile yeni sertifika alacaksanız önce yalnız HTTP bloğu hazırlayın:

```nginx
server {
	listen 80;
	server_name hoodmin.example.com;
	location ^~ /.well-known/acme-challenge/ {
		root /var/www/html;
		try_files $uri =404;
	}
	location / {
		return 404;
	}
}
```

Bunu `/etc/nginx/sites-available/hoodmin` dosyasına kaydedin. Aynı alan adı için başka etkin blok bırakmayın. Ardından:

```bash
install -d -m 0755 /var/www/html/.well-known/acme-challenge
ln -s /etc/nginx/sites-available/hoodmin /etc/nginx/sites-enabled/hoodmin
nginx -t
systemctl reload nginx
certbot certonly --webroot -w /var/www/html --domain hoodmin.example.com --email vpn@example.com --agree-tos --non-interactive
```

`--agree-tos`, sertifika otoritesinin hizmet koşullarını kabul eder; komutu çalıştırmadan önce koşulları değerlendirin. Geçerli sertifikanız zaten varsa bu adımı atlayıp sonraki blokta kendi sertifika yollarınızı kullanın.

## 5. Nginx ters vekilini etkinleştirme

Paketle gelen Nginx örneğini etkin yapılandırmaya kopyalayın:

```bash
install -m 0644 /usr/share/doc/hoodmin/examples/nginx-hoodmin.conf /etc/nginx/sites-available/hoodmin
```

Dosyadaki `hoodmin.example.com` adını ve sertifika yollarını kendi kurulumunuza göre düzenleyin. Örnek, `sites-enabled` bağlantısıyla etkinleştirilir. Bu bağlantıyı sertifika alma adımında oluşturduysanız aynı bağlantı kullanılır. Kaynak deposundaki karşılığı `deploy/nginx-hoodmin.conf` dosyasıdır.

**Nginx makinesinde** yapılandırmayı kontrol edip yükleyin:

```bash
ln -sfn /etc/nginx/sites-available/hoodmin /etc/nginx/sites-enabled/hoodmin
nginx -t
systemctl reload nginx
```

**Hoodmin makinesinde** paneli başlatın ve yükseltme durumunu kontrol edin:

```bash
hoodmin-cli service enable
hoodmin-cli service start
hoodmin-cli upgrade --status
```

HTTPS erişimini kontrol edin:

```bash
curl --fail --show-error --retry 5 --retry-delay 1 https://hoodmin.example.com/readyz
```

`hoodmin-cli service enable` ve `hoodmin-cli service start` yerine `systemctl enable --now hoodmin.service` de kullanılabilir. Panel hizmeti yükseltme yardımcısını da başlatır. `upgrade --status` çıktısında `phase` değeri `ready` olmalı, `/readyz` isteği başarılı dönmelidir. Başlangıçta denetim sürüyorsa kısa süre sonra tekrar kontrol edin. `needs_admin` için 3.3'teki uzak yönetici yapılandırmasını, diğer hatalar için Hoodmin makinesindeki günlüğü inceleyin:

```bash
journalctl -u hoodmin-upgrade.service -u hoodmin.service -n 50 --no-pager
```

Sertifika yenilenince Nginx'i yeniden yüklemek için **Nginx makinesindeki** `/etc/letsencrypt/renewal-hooks/deploy/hoodmin-nginx` dosyasına şunu yazın ve `chmod 0755` uygulayın:

```sh
#!/bin/sh
set -e
/usr/sbin/nginx -t
/bin/systemctl reload nginx
```

```bash
systemctl enable --now certbot.timer
certbot renew --dry-run
```

Bu Certbot zamanlayıcısı **panelin HTTPS sertifikasını** yönetir. VPN sertifikası için panelden [AutoSign](autosign.md) kullanın; aynı VPN sertifikasını iki farklı zamanlayıcıya bağlamayın. Ayrı VPS üzerinden vekilleme gerekiyorsa [çok katmanlı vekil başvurusunu](web-sunumu.md#4-ayrı-vps-bütün-istekleri-vekiller) okuyun.

Nginx’in statikleri doğrudan sunmasını isterseniz [iki sunum biçimi ve ayrı makine kurulumu](web-sunumu.md) kılavuzunu kullanın. Tek paket `/usr/share/hoodmin/web/` ağacını kurar; ayrı Nginx’e yalnız bu ağaç kopyalanır.

## 6. İlk giriş ve VPN sunucusu

Tarayıcıdan `https://hoodmin.example.com` adresini açın. İlk sahip e-postası/parolasıyla giriş yapın; **Hesabım** bölümünden parolayı değiştirin. **Sunucular → Sunucu ekle** ile devam edin. [Elkitabı](elkitabi.md), sunucuyu bağlama ve ilk VPN anahtarını oluşturma adımlarını içerir.

## Dosyalar ve işletim

| Kaynak | Konum |
|---|---|
| Hizmet / CLI | `/usr/bin/hoodmin` / `/usr/bin/hoodmin-cli` |
| systemd hizmetleri | `hoodmin.service` (hoodmin), `hoodmin-upgrade.service` (root) |
| Yükseltme politikası / durum | `/etc/hoodmin/upgrade.json` (0600), `/var/lib/hoodmin-upgrade/state.json` |
| Yapılandırma | `/etc/hoodmin/hoodmin.json`, root:hoodmin 0640 |
| Ana anahtar | `/var/lib/hoodmin/master.key`, hoodmin:hoodmin 0600 |
| AutoSign dosyaları | `/var/lib/hoodmin/acme/` |
| İlk sahip bilgileri | `/root/hoodmin-first-owner.json`, 0600 |
| Statik arayüz | `/usr/share/hoodmin/web/` |
| Belgeler | `/usr/share/doc/hoodmin/docs/` |

Veritabanı adı ve rol, bağlantı dizesinden okunur. `hoodmin` sistem hesabı panel giriş hesabı değildir. Yerel soket ve uzak TLS seçenekleri aynı şema/kiracı korumasını kullanır.

Yapılandırma veya veritabanı erişilemiyorsa hizmet kapanmaz. Tarayıcı kısa bir hata gösterir; ayrıntı `journalctl -u hoodmin.service` içindedir. Bağlantı geri geldiğinde otomatik toparlanır. `/healthz` HTTP sürecinin çalıştığını, `/readyz` veritabanı/uygulamanın hazır olduğunu bildirir. `listen` veya `trusted_proxies` değişikliğinde hizmeti yeniden başlatın.

## Bakım ve kaynak paket

Paket güncellemeleri için [yükseltme kılavuzunu](yukseltme.md), kurtarma ve düzenli kopyalar için [yedekleme kılavuzunu](yedekleme.md) kullanın. Kaynaktan Debian paketi üretme adımları [geliştirme başvurusunda](dogrulama.md) yer alır.

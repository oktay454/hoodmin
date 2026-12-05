# Geliştirme ve doğrulama başvurusu

Bu belge geliştiriciler içindir. Son kullanıcı adımları [elkitabında](elkitabi.md), dağıtım [Debian kurulum kılavuzunda](uretim-kurulumu.md) bulunur.

## Kaynak ve araçlar

- `crates/manager`: Rust uygulaması, statik SPA, JSON veri modelleri, dil sözlükleri ve CLI.
- `crates/protocol`: VpnHood tel sözleşmesi, anahtar biçimleri ve alan kataloğu.
- `migrations`: sıralı PostgreSQL şema geçişleri. **Uygulanmış dosyalar değiştirilmez**; yeni geçiş eklenir.
- `scripts`: paket lisans envanteri, protokol kataloğu ve bütünleşim sınaması araçları.
- `deploy`: Nginx, systemd ve yapılandırma örnekleri.
- `tests`: HTTPS/PostgreSQL/.NET bütünleşim ve gerçek sunucu sınamaları.
- `work`: Git dışı özel sınama ve çıktı alanı; sırları depoya veya pakete eklemeyin.

Rust sürümü `rust-toolchain.toml`, bağımlılıklar `Cargo.lock`, Debian gereksinimleri `debian/control` içindedir. Derleme için Rust/Cargo, Debian `build-essential`, `debhelper`, `dpkg-dev`, `pkg-config`, `libssl-dev` ve Python 3 gerekir. Temel sınama ortamı Debian 13 ve PostgreSQL 17'dir.

VpnHood protokol karşılaştırmaları .NET 10 SDK ve ayrı bir VpnHood kaynak ağacı kullanır. Varsayılan dizin `../VpnHood-Current` olur. Başka bir konum kullanmak için `VPNHOOD_SOURCE` ortam değişkenine mutlak yolu verin. Hazır VpnHood sunucu dağıtımı, gerçek VPN bağlantı sınamaları için ayrı makinede kurulur.

## Derleme ve statik denetim

```bash
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
dpkg-buildpackage -b -us -uc
```

Rust zinciri rustup ile kurulmuşsa `dpkg` paket bağımlılığı kaydını göremez. Tüm derleme bağımlılıklarını elle doğruladıktan sonra `dpkg-buildpackage -d -b -us -uc` kullanılabilir.

`cargo audit --deny warnings`, ayrıca kurulu `cargo-audit` ve güncel güvenlik veritabanı gerektirir. Bu aracı çalıştırmadan yapılmış bir denetim sonucu varsaymayın. Paket, Rust sınamalarını derleme sırasında çalıştırır; Lintian ile paket çıktısını ayrıca inceleyin.

## Bütünleşim sınamaları

Bunlar **ayrılmış QA ortamı** içindir; üretimde doğrudan çalıştırmayın. Bazıları sunucu ayarlarını/sertifikasını değiştirir, HTTP alıcısı açar veya hizmeti yeniden başlatır. Önce her dosyanın ön koşullarını ve hedefini okuyun.

`tests/test_runtime_cli.py`, kullanılmayan QA kurulumunda ayrı PostgreSQL kümesi ve HTTPS vekili açar. Uygulama rolü ile yönetici rolünü ayırır, HTTPS ve veritabanı için geçici CA'lar ile sınama hesabını oluşturur, sonra kaldırır. Mevcut `/etc/hoodmin`, sistem hesabı veya ilk sahip dosyası varsa başlamaz. Sınama için gerekli Debian araçları önceden bulunmalıdır; betik paket kurmaz.

| Araç | Amaç |
|---|---|
| `tests/test_package_upgrade.py ESKI_DEB YENI_DEB` | Ayrılmış boş Debian kapsayıcısında gerçek dpkg/systemd geçişi; uzak TLS/yerel peer, bağlantı kesintisi, hizmet durumu, kalıcı hata, dosya/PG kilidi ve öldürülen işin doğrulanmış yedekle devamı. |
| `tests/test_runtime_cli.py` | Yapılandırılmamış başlangıç, doğrulanmış PostgreSQL TLS, JSON içinde yükseltme bağlantısı ve tek seferlik içe aktarım, CLI üzerinden IP/CIDR tanımlama/temizleme, yerel peer kimliğiyle anahtar döndürme, CLI/insan/bot API, kesinti/toparlanma ve şifreli dış yedek. |
| `tests/test_operations.py` | Kiracı/rol/CSRF sınırları, agent yapılandırması, sürüm çatışmaları, bütün şifreli tabloların döndürülmesi, kesinti enjeksiyonu, saklama ve bildirim hata/iyileşme geçişleri. Yalnız üstteki betik çağırır. |
| `tests/notification_fixture.py` | Yalnız QA içinde geçici IP/DNS/CA ve bağımsız TLS webhook/SMTPS alıcıları; gerçek TLS doğrulamasıyla teslim. Üst betiğin sonlandırma bloğu geçici ayarları kaldırır. |
| `tests/static_serving.py` | Üstteki izole betikle paket Nginx örnekleri, dahili/statik/ayrı HTTPS sunum, gerçek dosya kopyası, derin bağlantı, 404, durdurulmuş hizmet ve yanlış arka uç sertifika adı. |
| `tests/test_network_listener.py /MUTLAK/YOL/hoodmin.deb` | QA makinesinde paketi kurmadan geçici dizine açar; boş vekil listesiyle ağda dinleme, doğrudan bağlantılar, IP/CIDR yapılandırmasını okuma ve tek Nginx ile doğrudan HTTP arka uç/HTTPS ön uç sunumunu sınar. Vekil başlığı güveni Rust birim sınamalarında ayrıca denetlenir. Mevcut hizmetleri değiştirmez; Nginx/OpenSSL araçları ve loopback dışı IPv4 gerekir. |
| `tests/test_upgrade_ui.mjs` | Yerel statik arayüz ve sahte 503 API ile beş hazırlık durumu; Türkçe/İngilizce/Arapça, RTL, tema/dil kontrolleri, mobil taşma ve otomatik giriş ekranına geçiş. Üretim hesabı gerekmez. |
| `tests/test_server_management.py` | Üstteki izole runtime düzeneğinde kurulum komutunu tekrar alma, UTC sertifika tarihi, silmede rol/kiracı/CSRF/onay sınırları, aktif iş/yayım engelleri ve bağlı VPN kayıtlarının işlemsel temizliği. Doğrudan üretimde çalıştırılmaz. |
| `tests/real_server_fixture.py` | `HOODMIN_QA_VPNHOOD_DISTRIBUTION` resmî hazır 9.1.878 dağıtım dizinini gösteriyorsa üstteki sınama bunu geçici alanda ayrıcalıksız çalıştırır; gerçek `/api/tower` yapılandırma/durum onayını bekler ve süreci/dosyaları temizler. Paket kurmaz, üretim hizmetini başlatmaz. VPN istemcisiyle uçtan uca trafik sınamasının yerine geçmez. |
| `tests/test_server_management_ui.mjs` | Sahte API ile Chromium'da üç dilde tarih/saat dilimi, JSON'dan ayrı kopyalanabilir kurulum komutu, mobil taşma ve sunucu silme onayı. Debian Node.js 20 için `node --experimental-websocket tests/test_server_management_ui.mjs` kullanın. |
| `tests/test_native_acme.py` | Yerel, bağımsız Pebble test CA’sı gerçek HTTP-01 yanıtını alır. Kayıtlı hesaptan/talepten devam, sertifika önbelleği, ARI, yenileme, iletişim güncelleme, hatalı anahtar reddi ve PFX dönüşümü sınanır. |
| `tests/test_spa.mjs` | Gerçek API'ye bağlı Chromium'da giriş, ekranlar, 47 alan, onay, tema/dil/RTL ve mobil taşma. Node.js'in yerel DevTools protokolü kullanılır; npm bağımlılığı yoktur. |
| `scripts/test-contract.sh`, `tests/ContractProbe` | Hazır .NET türleriyle protokol/anahtar/istemci kanıtı karşılaştırması; ayrıca ayrılmış hedef/veritabanı ister. |
| `tests/ConnectionProbe`, `tests/UdpProbe` | Hazır VPN'e gerçek istemci veri yolu/TCP/UDP/QUIC. |

Tarayıcı sınaması için QA makinesinde `HOODMIN_QA_BROWSER_WAIT=500 python3 tests/test_runtime_cli.py` çalıştırın. `BROWSER_READY` satırındaki dizinden `tls/ca.crt` dosyasını ve QA makinesinden `/root/hoodmin-first-owner.json` dosyasını yerel `work/browser-qa/` dizinine sırasıyla `ca.crt` ve `owner.json` olarak alın. Hesap dosyasını 0600 izinle tutun. QA ayrı bir makinedeyse `ssh -N -L 127.0.0.1:3459:127.0.0.1:3459 root@QA_MAKINESI` ile HTTPS tüneli açın. `tests/browser_proxy.py` yalnız loopback üzerinde dinler ve `localhost:3459` adresindeki QA sertifikasını doğrular. Yerelde `python3 tests/browser_proxy.py` ile vekili çalıştırın. Chromium'u `--headless --remote-debugging-port=33481 --user-data-dir=work/browser-qa/chromium` ile başlatıp `node tests/test_spa.mjs` çalıştırın. İşiniz bittiğinde QA çalışma dizinine `browser-finished` işareti koyarak temizliği başlatabilirsiniz.

Canlı CA doğrulaması ayrıca gerçek DNS/dış TCP80, kullanıcı tarafından kabul edilmiş CA koşulları ve ayrılmış hedef gerektirir. Test CA sertifikasının uygulanmadığı, gerçek sertifikanın CA/DNS/PFX eşleşmesi ve yenileme denemesi ayrı denetlenir. Testin başarılı olması uzun süreli üretim yükü veya bağımsız güvenlik denetimi anlamına gelmez.

## Paket ve belge doğrulaması

Paketin sır içermediğini, hizmetin ayrıcalıksız olduğunu, yeni kurulumun otomatik dışa açılmadığını ve geçişlerin ikinci kez çalıştırılabildiğini kontrol edin. Kurtarmayı ayrı veritabanında yedekteki ana anahtarla sınayın. Dil sözlüklerinin anahtarları eşleşmeli; her görünümün kullandığı metin karşılıkları olmalıdır. Markdown bağlantıları hem depoda hem pakette aynı dizin düzenini kullanmalıdır.

## Lisans ve dağıtım

Hoodmin kaynak kodu ve belgeleri GPL-3.0-or-later kapsamındadır. [Lisans metni](../LICENSE). Rust bağımlılıkları kendi lisanslarıyla gelir. Paket derlemesi, Cargo bildirimlerini `dependency-licenses.json` dosyasına ve kilitli bağımlılıkların lisans metinlerini `dependency-notices/` dizinine yerleştirir. Debian sistem kitaplıklarının bildirimleri kendi paketlerinde bulunur.

İkili paket dağıtımında, o pakete karşılık gelen kaynak kodunu ve derleme dosyalarını GPL'nin kaynak sağlama koşullarına uygun biçimde erişilebilir kılın. VpnHood kaynak ve hazır dağıtımı ayrı projeye aittir.

## Yerleşik ACME sınaması

Sınama makinesine Let’s Encrypt’in [resmî Pebble dağıtımından](https://github.com/letsencrypt/pebble/releases) Linux mimarisine uygun ikiliyi ayrı çalışma dizinine alın, yayımlanan SHA-256 özetiyle doğrulayın ve çalıştırılabilir yapın. Üretim hizmeti kurmayın. Var olan Rust, Python 3 ve OpenSSL araçlarıyla:

```bash
HOODMIN_QA_PEBBLE=/AYRI_QA_DIZINI/pebble python3 tests/test_native_acme.py
```

Betik geçici TLS sertifikası, CA ve HTTP-01 yanıtlayıcısını yalnız loopback üzerinde çalıştırır; sistem güven deposunu değiştirmez ve dış CA’ya talep göndermez. TLS doğrulaması kapatılmaz. Gerçek HTTP-01 doğrulaması kullanılır; `PEBBLE_VA_ALWAYS_VALID` etkinleştirilmez. Süreçler ve geçici dosyalar çıkışta temizlenir. Başarısız nonce, CA’nın normal test davranışı kapsamında yeniden denenir.

Boş Debian QA makinesindeki veritabanı/anahtar bütünleşmesi için `HOODMIN_QA_NATIVE_ACME=1 HOODMIN_TEST_SKIP_REGRESSION=1 python3 tests/test_runtime_cli.py` kullanın. Şifreli ACME kontrol noktaları, sona ermiş iş kirası, kiracı RLS ayrımı ve gerçek anahtar döndürme bu geçici PostgreSQL ortamında sınanır. Bu betik yapılandırılmış panelde çalıştırılmamalıdır. [Kitaplık seçimi](acme-kitapligi.md).

Son geçişin dar kapsamlı paket sınaması için `HOODMIN_QA_UPGRADE_SMOKE=1 python3 tests/test_package_upgrade.py /ESKI/hoodmin.deb /YENI/hoodmin.deb` kullanılabilir. Bu kip gerçek paket yükseltmesini, uzak veritabanı kesintisinden sonra otomatik geçişi ve VPN kimliklerinin korunmasını doğrular; eski sürüme özel hata enjeksiyonu bölümlerini çalıştırmaz.

Paket yönetimini uygulama hazırlığından bağımsız sınamak için `HOODMIN_QA_UPGRADE_ASYNC=1 python3 tests/test_package_upgrade.py /ESKI/hoodmin.deb /YENI/hoodmin.deb` kullanın. Bu kip, yedekleme hatası sırasında kurulmuş paket durumu ve temiz dpkg denetimi, arka plan tekrarları, eksik mevcut anahtarın yeniden üretilmemesi, hatalı şema/yapılandırma ve müdahalesiz toparlanmayı sınar. Gerçek Nginx bütün istekleri Hoodmin’e iletir; sayfalar/sabit dosyalar erişilebilirken API hazırlığı kapalı kalır. İsteğe bağlı `HOODMIN_QA_PREVIOUS_FAILED_DEB` ile önce eski paketin yarım kalan kurulumunu oluşturup yeni paketin bunu tamamladığı doğrulanır. Yalnız boş QA ortamında çalıştırın.

## Hesap güvenliği ve kayıt yaşam döngüsü

`tests/test_runtime_cli.py`, kendi geçici PostgreSQL/TLS ortamında `test_record_removal.py` ve `test_account_security.py` betiklerini de çalıştırır. Gerçek API'de silme onayı, CSRF/Origin, rol/kiracı sınırı, bağlı verilerin işlemsel temizliği, VpnHood erişim kodu biçimi ve kodla gerçek oturum açma sınanır.

TOTP sınaması kitaplıktan bağımsız Python HMAC-SHA1 ile kod üretir; geçerlilik, tekrar kullanım, kurtarma kodunun tek kullanımlılığı, şifreli saklama ve anahtar döndürme denetlenir. `test_passkeys.mjs`, yalnız bu izole ortamda Chromium'un CTAP2 sanal doğrulayıcısıyla gerçek imzalı WebAuthn kaydı/girişi, geçersiz origin/imza reddi, tek kullanımlık sınama verisi, kullanıcı doğrulaması ve anahtar silmeyi sınar. QA'nın yalnız geçici yaprak sertifikası SPKI değeri tarayıcıya tanıtılır; genel TLS doğrulaması kapatılmaz. Gerçek biyometrik cihaz veya farklı tarayıcılarda kullanıcı deneyimi sınamasının yerine geçmez.

Acil root sıfırlaması ve parola/TOTP/CLI girişleri de aynı geçici hesaplarla doğrulanır. Üretim hesabının TOTP sırrı veya geçiş anahtarı sınama için kullanılmaz.

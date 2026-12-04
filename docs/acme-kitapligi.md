# Yerleşik ACME istemcisi seçimi

Hoodmin, uzak VPN sunucusunun sertifikasını yönetir. HTTP-01 doğrulamasını panelin TLS dinleyicisine bağlamak yerine ilgili VPN sunucusuna iletmek; hesap, talep ve yenileme durumunu kiracı bazında saklamak gerekir. Bu nedenle seçilen kitaplık **instant-acme 0.8.6**’dır. Sürüm Cargo.lock ile sabitlenir.

## Karşılaştırma

4 Aralık 2026 tarihinde crates.io sürümleri ve birincil belgeler karşılaştırıldı:

| Kitaplık | İncelenen sürüm / son sürüm tarihi | Hoodmin açısından değerlendirme |
|---|---|---|
| [instant-acme](https://github.com/djc/instant-acme) | 0.8.6 / 3 Aralık 2026 | Tokio ile eşzamansız ACME, serileştirilebilir hesap kimliği, mevcut talebi sürdürme, iletişim güncelleme ve ARI desteği; uzak HTTP-01 dağıtımını uygulamanın denetlemesine uygun. |
| [rustls-acme](https://docs.rs/rustls-acme/latest/rustls_acme/) | 0.15.4 / 11 Ağustos 2026 | HTTP-01 ve TLS-ALPN-01 destekler; temel tasarımı TLS sunum akışıyla bütünleşir. Bağımsız düşük seviyeli ACME modülü belgelerinde tamamlanmamış ve kararlılık güvencesi dışında belirtilir. |
| [acme-lib](https://github.com/algesten/acme-lib) | 0.9.1 / 24 Ocak 2024 | Sertifika yönetimi sunar; incelenen yayımlanmış sürüm ve API, Hoodmin’in eşzamansız, kalıcı iş modelinde instant-acme kadar uygun değildi. |
| [lers](https://github.com/akrantz01/lers) | 0.4.0 / 4 Nisan 2023 | ACME istemcisi; yayımlanmış sürüm takvimi daha eski. |
| [acme2](https://github.com/lucacasonato/acme2) | 0.5.1 / 2 Mayıs 2022 | Eşzamansız istemci; yayımlanmış sürüm takvimi daha eski. |

Tarihler crates.io’nun ilgili paket sürüm kayıtlarından alınmıştır: [instant-acme](https://crates.io/crates/instant-acme), [rustls-acme](https://crates.io/crates/rustls-acme), [acme-lib](https://crates.io/crates/acme-lib), [lers](https://crates.io/crates/lers), [acme2](https://crates.io/crates/acme2). Eski sürüm tarihi tek başına projenin terk edildiği anlamına gelmez. Seçim, indirme sayısından çok Hoodmin’in uzak doğrulama ve kalıcı iş gereksinimine dayanır; bütün kullanım alanları için tek bir “en iyi” kitaplık iddiası değildir.

## Bütünleşme

- Protokol kitaplığı JWS imzasını, nonce akışını, hesapları ve sertifika taleplerini yürütür. Hoodmin’in mevcut Reqwest/OpenSSL HTTPS taşıması Debian’ın CA deposunu doğrular; yönlendirmeler kapalıdır, bağlantı/istek zaman aşımı ve yanıt boyutu sınırı vardır. İmza için `ring` kullanılır; ikinci bir TLS istemcisi kurulmaz.
- HTTP-01 token’ı kiracı/sunucu bağlamında yayımlanır. VPN sunucusunun yapılandırmayı uyguladığı görülmeden CA doğrulaması başlatılmaz. Geçici dinleyici ayarı işlem sonunda geri yüklenir.
- Hesap kimliği, talep URL’si ve özel anahtar her önemli aşamada şifreli PostgreSQL kaydına yazılır. Yeniden başlatma mevcut talebi sürdürür. Yalnız kesinleşmiş veritabanı kayıtları yeniden kullanılabilir; dış CA işlemi ile veritabanı kaydı arasında dağıtık işlem garantisi yoktur.
- Sertifika anahtarı ve alan adı denetlenir; gerçek CA zinciri sistem güven deposuyla doğrulanır. Zincir ve anahtar PFX’e dönüştürülerek VpnHood yapılandırmasına uygulanır; uygulama onayı beklenir. Test CA sertifikası uygulanmaz.
- ARI yenileme penceresi tercih edilir; erişilemezse ömrün üçte ikisi kullanılır. Hesap ve son sertifika korunarak gereksiz tekrar talepler önlenir. HTTP 429/503 yanıtındaki `Retry-After` sonraki hata denemesinde dikkate alınır.
- Kitaplığın bütün özellikleri ürün özelliği sayılmaz: bu bütünleşme tek FQDN, HTTP-01 ve Let’s Encrypt test/gerçek CA içindir. DNS-01, joker sertifika, başka CA veya sertifika iptal arayüzü sunulmaz.

Kullanım ve geçiş: [AutoSign](autosign.md). Bağımsız protokol sınaması: [doğrulama](dogrulama.md).

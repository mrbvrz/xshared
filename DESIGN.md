# DESIGN.md: xshared

## Identitas & Karakter
- **Produk**: `xshared`, aplikasi desktop Rust dan server berbagi berkas HTTP lokal (konsep FTP lewat peramban) untuk jaringan area lokal (LAN).
- **Arah Visual**: **Cukup Themes** dengan mode tiga kondisi: **System**, **Dark** (`cukup-kopi`), dan **Light** (`cukup-terang`). Esensialisme visual tanpa distraksi neon, mengutamakan keterbacaan tabel berkas, kontras tinggi yang tetap nyaman di mata, dan kontrol langsung yang jujur.
- **Dial**: `ENERGY 1 / RHYTHM 1 / MOTION 1`

## Keputusan Visual (R-31: Alasan Satu Baris)
- **Mengapa palet warna ini?** Menggunakan sistem token Cukup Themes dengan pemetaan langsung ke mode **Dark** (`cukup-kopi`, aksen Persimmon `#E87D4B` di atas latar `#161413`), **Light** (`cukup-terang`, aksen `#B04F12` di atas latar `#FAF8F5`), serta **System** (mengikuti preferensi tema OS secara otomatis) untuk menjaga konsistensi lingkungan kerja pemilik sekaligus memenuhi kontras teks WCAG AA (>= 4.5:1) dan batas komponen interaktif (>= 3:1).
- **Mengapa tata letak ini?** Struktur satu fokus utama per layar: bilah kendali server dan jalur direktori di bagian atas, diikuti langsung oleh tabel berkas dan panel unggahan tanpa seksi pemasaran buatan, karena tujuan pengguna adalah memantau server, menelusuri direktori, mengunduh, dan mengunggah berkas.
- **Mengapa tipografi ini?** Menggunakan **Uncut Sans** (`UncutSans-Variable`) sebagai font bawaan untuk seluruh elemen antarmuka web dan aplikasi desktop sesuai arahan pemilik guna menghadirkan karakter geometris humanis yang tajam dan seragam.
- **Mengapa jarak (spacing) ini?** Skala spasi 4px/8px/16px/24px yang padat namun bernapas agar daftar berkas yang panjang tetap mudah dipindai di desktop maupun layar ponsel tanpa membuang ruang vertikal.
- **Mengapa menggunakan baris tabel dan kartu ringkas?** Daftar berkas ditampilkan dalam `<table>` semantik yang dapat diurutkan karena pengguna membandingkan nama, ukuran, dan waktu modifikasi secara sejajar, lalu bertransformasi menjadi kartu bertumpuk (`@container (width < 640px)`) di layar sempit agar tidak meluber secara horizontal.
- **Mengapa menggunakan ikon ini?** Ikon aplikasi utama dibangun menggunakan struktur macOS Squircle berkonsep sama dengan Squelch (proporsi squircle 82%, *specular top rim*, cincin siaran konsentris, dan lambang kapsul dua arah unggah/unduh dengan gradien Persimmon Cukup Kopi `#F2976C` ke `#9A3616`), sedangkan di dalam tabel hanya menggunakan ikon SVG garis fungsional untuk membedakan folder, berkas, dan arah urutan kolom.

<div align="center">

<img src="docs/icon.png" width="140" alt="Ikon Kabegami">

# Kabegami 壁紙

**Bikin desktop-mu hidup. Video dan GIF jadi wallpaper, tanpa bikin PC ngos-ngosan.**

![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011%20(64--bit)-0B1630?style=for-the-badge)
![Rust](https://img.shields.io/badge/dibuat%20dengan-Rust-142445?style=for-the-badge&logo=rust)
![Offline](https://img.shields.io/badge/100%25-offline-4DA3FF?style=for-the-badge)

[**⬇ Unduh Kabegami**](../../releases/latest) · [Cara pakai](#-cara-pakai) · [Tanya jawab](#-tanya-jawab)

</div>

---

## ✨ Kenapa Kabegami?

| | |
|---|---|
| 🪶 **Enteng** | Video disiapkan sekali, lalu diputar langsung oleh kartu grafis. |
| 😴 **Tahu diri** | Berhenti sendiri saat desktop tertutup, main game full screen, layar terkunci, atau mode hemat baterai. |
| 🖥️ **Multi layar** | Nyalakan atau matikan wallpaper di tiap layar. |
| 🔒 **Privat** | Tidak pernah tersambung ke internet. |
| 🌙 **Biru gelap** | Tampilan kalem yang enak dilihat. |
| 🇮🇩 **Bahasa Indonesia** | Bisa ganti ke English dari ikon di samping jam. |

## 🚀 Mulai dalam 3 langkah

1. **Unduh** `kabegami.exe` dari halaman [Releases](../../releases/latest), taruh di folder yang tidak akan kamu pindah. Tanpa instalasi.
2. **Buka**, lalu klik **+** atau seret video ke jendelanya.
3. **Selesai.** Tunggu sebentar, wallpaper bergerak muncul di belakang ikon desktop.

> [!NOTE]
> File exe belum ditandatangani, jadi Windows mungkin memberi peringatan. Klik **More info → Run anyway**.

## 🎮 Cara pakai

| Mau apa? | Caranya |
|---|---|
| Tambah wallpaper | Klik **+** atau seret file ke jendela |
| Ganti wallpaper | Klik gambarnya |
| Hapus | Klik **x** di pojok gambar |
| Pilih layar | Klik nomor layar di bawah |
| Jalan otomatis saat PC menyala | Roda gigi → **Jalankan saat Windows mulai** |
| Sembunyikan jendela | Tombol **−** (wallpaper tetap jalan) |
| Keluar | Tombol **x** di kanan atas |

**Format yang didukung:** MP4, MKV, WebM, MOV, AVI, WMV, GIF, dan format lain yang bisa dibuka Windows.

## 💬 Tanya jawab

<details>
<summary><b>Kok tidak ada suaranya?</b></summary>

Sengaja. Wallpaper tidak seharusnya berisik.
</details>

<details>
<summary><b>Video aslinya boleh dihapus?</b></summary>

Boleh. Kabegami memutar salinan ringannya sendiri.
</details>

<details>
<summary><b>Muncul pesan codec kurang?</b></summary>

Untuk video HEVC atau AV1, pasang codec-nya dari Microsoft Store.
</details>

<details>
<summary><b>Cara menghapus Kabegami?</b></summary>

Matikan <b>Jalankan saat Windows mulai</b>, keluar dari aplikasi, hapus exe-nya, lalu hapus folder <code>%LOCALAPPDATA%\Kabegami</code>.
</details>

## 🛠️ Build sendiri

Pasang [Rust](https://rustup.rs) dan **Desktop development with C++** dari Visual Studio, lalu:

```powershell
cargo build --release
```

Hasilnya ada di `target\release\kabegami.exe`.

## 📄 Lisensi

Dirilis dengan [lisensi MIT](LICENSE).

<div align="center">

Dibuat oleh **YourFML** 💙

</div>

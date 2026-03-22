# Mac Storage Analyzer & Cleaner

A blazing-fast, multi-core Terminal User Interface (TUI) application designed to instantly find and help you clean massive files and space-hogging directories (like Xcode DerivedData, Docker Virtual Disks, and deeply nested Caches) on your Mac.

Written entirely in Rust for maximum speed and zero background friction.

## How to Run (No Installation Required!)

Because the compiled macOS binary is included in this repository, you **do not** need to install Python, Node, Rust, or any dependencies. 

1. Open your Terminal and clone this repository:
   ```bash
   git clone https://github.com/YOUR_USERNAME_HERE/mac-cleaner.git
   cd mac-cleaner
   ```
2. Simply execute the pre-built binary:
   ```bash
   ./target/release/mac-cleaner
   ```

*(Optional: You can move the binary to your global path if you want to run it from anywhere without the `./target/release/` prefix!)*
```bash
sudo cp target/release/mac-cleaner /usr/local/bin/
```

## Features

- **Virtual Hotspots Menu:** Instantly jump into your Mac's most notorious caches instead of hunting for them.
- **Massively Parallel:** Uses `rayon` to span size-calculating threads across all your CPU cores simultaneously.
- **Real-Time Progress:** Visually watch the Megabytes count up rather than staring at a frozen screen.
- **State Caching:** Previously calculated directory paths load instantaneously when returning.
- **Safe Safe Deletion:** Press `d` or `Delete` to permanently erase heavy files with an interactive confirmation modal.

## Usage Flags

Launch the visual hotspot menu (default):
```bash
./target/release/mac-cleaner
```

**(Advanced) Global Deep Search:** Find every file/folder anywhere in your home directory larger than 500MB, outputted as a massive flat UI list:
```bash
./target/release/mac-cleaner --flat --min-size 500
```

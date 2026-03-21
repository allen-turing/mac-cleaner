#!/usr/bin/env python3

import os
import sys
import argparse
from pathlib import Path

def format_size(size_bytes):
    if size_bytes == 0:
        return "0 B"
    size_name = ("B", "KB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB")
    i = 0
    p = float(size_bytes)
    while p >= 1024 and i < len(size_name) - 1:
        p /= 1024.0
        i += 1
    return f"{p:.2f} {size_name[i]}"

def get_dir_size(path):
    total = 0
    try:
        with os.scandir(path) as it:
            for entry in it:
                try:
                    if entry.is_file(follow_symlinks=False):
                        stat = entry.stat(follow_symlinks=False)
                        total += stat.st_blocks * 512 if hasattr(stat, 'st_blocks') else stat.st_size
                    elif entry.is_dir(follow_symlinks=False):
                        total += get_dir_size(entry.path)
                except (PermissionError, FileNotFoundError, OSError):
                    pass
    except (PermissionError, FileNotFoundError, OSError):
        pass
    return total

def scan_hotspots():
    home = Path.home()
    hotspots = {
        "Downloads": home / "Downloads",
        "Caches": home / "Library" / "Caches",
        "Logs": home / "Library" / "Logs",
        "Trash": home / ".Trash",
        "Xcode DerivedData": home / "Library" / "Developer" / "Xcode" / "DerivedData",
        "Xcode Archives": home / "Library" / "Developer" / "Xcode" / "Archives",
        "iOS DeviceSupport": home / "Library" / "Developer" / "Xcode" / "iOS DeviceSupport",
        "Docker Volumes": home / "Library" / "Containers" / "com.docker.docker" / "Data" / "vms",
    }
    
    results = {}
    print("\n[+] Scanning common space-hogging directories...")
    for name, path in hotspots.items():
        if path.exists() and path.is_dir():
            size = get_dir_size(path)
            results[name] = size
            print(f"  - {name}: {format_size(size)}")
        else:
            results[name] = 0
            
    return results

def find_large_files(start_path, min_size_mb, max_results=20):
    min_size_bytes = min_size_mb * 1024 * 1024
    large_files = []
    
    print(f"\n[+] Deep scanning for files larger than {min_size_mb}MB in {start_path} (this may take a minute)...")
    
    def _scan(path):
        try:
            with os.scandir(path) as it:
                for entry in it:
                    try:
                        if entry.is_file(follow_symlinks=False):
                            stat = entry.stat(follow_symlinks=False)
                            size = stat.st_blocks * 512 if hasattr(stat, 'st_blocks') else stat.st_size
                            if size >= min_size_bytes:
                                large_files.append((entry.path, size))
                        elif entry.is_dir(follow_symlinks=False):
                            name = entry.name
                            if name in ['.git', 'node_modules', 'Library', '.Trash', 'Applications']:
                                continue
                            _scan(entry.path)
                    except (PermissionError, FileNotFoundError, OSError):
                        pass
        except (PermissionError, FileNotFoundError, OSError):
            pass

    _scan(start_path)
    
    large_files.sort(key=lambda x: x[1], reverse=True)
    return large_files[:max_results]

def generate_suggestions(hotspots_results):
    print("\n[+] Suggestions for space reclamation:")
    suggestions = []
    
    if hotspots_results.get("Trash", 0) > 1024 * 1024 * 100:
        suggestions.append(f"-> Empty your Trash to free up {format_size(hotspots_results['Trash'])}.")
    
    if hotspots_results.get("Downloads", 0) > 1024 * 1024 * 1024 * 1:
        suggestions.append(f"-> Review your Downloads folder. It is taking {format_size(hotspots_results['Downloads'])}.")
        
    if hotspots_results.get("Caches", 0) > 1024 * 1024 * 1024 * 1:
        suggestions.append(f"-> You can safely clear Library/Caches to free {format_size(hotspots_results['Caches'])}.")
        
    if hotspots_results.get("Xcode DerivedData", 0) > 1024 * 1024 * 1024 * 1:
        suggestions.append(f"-> Xcode DerivedData is taking {format_size(hotspots_results['Xcode DerivedData'])}. This can be safely deleted.")

    if hotspots_results.get("Docker Volumes", 0) > 1024 * 1024 * 1024 * 5:
        suggestions.append(f"-> Docker Volumes are taking {format_size(hotspots_results['Docker Volumes'])}. Consider running 'docker system prune' or clearing Docker Desktop data.")

    if not suggestions:
        suggestions.append("-> Your targeted folders are relatively clean!")
        
    for s in suggestions:
        print(s)

def main():
    parser = argparse.ArgumentParser(description="Minimal Mac Storage Analyzer")
    parser.add_argument("--min-size", type=int, default=100, help="Minimum file size in MB to report (default: 100)")
    parser.add_argument("--top", type=int, default=20, help="Number of top large files to show (default: 20)")
    parser.add_argument("--skip-deep", action="store_true", help="Skip deep file scanning")
    
    args = parser.parse_args()
    
    print(f"=== Mac Storage Analyzer ===")
    
    results = scan_hotspots()
    
    if not args.skip_deep:
        large_files = find_large_files(Path.home(), args.min_size, args.top)
        
        print(f"\n[+] Top {len(large_files)} largest files (> {args.min_size}MB) in non-system directories:")
        if large_files:
            home_str = str(Path.home())
            for path, size in large_files:
                display_path = f"~{path[len(home_str):]}" if path.startswith(home_str) else path
                print(f"  {format_size(size):>10} : {display_path}")
        else:
            print("  No large files found matching the criteria.")
    generate_suggestions(results)
    print("\n=== Scan Complete ===")
    
if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        print("\nScan interrupted by user.")
        sys.exit(1)

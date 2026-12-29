#include <windows.h>
#include <string.h>

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--install") == 0) {
        char path[MAX_PATH];
        if (GetFileAttributesA("Z:\\input\\private.txt") != INVALID_FILE_ATTRIBUTES) return 2;
        if (!GetModuleFileNameA(NULL, path, MAX_PATH)) return 3;
        if (!CreateDirectoryA("C:\\Example", NULL)) return 4;
        if (!CopyFileA(path, "C:\\Example\\game.exe", TRUE)) return 5;
        return 0;
    }
    if (argc == 2 && strcmp(argv[1], "--wait") == 0) {
        Sleep(60000);
        return 0;
    }
    if (argc != 2 || strcmp(argv[1], "argument with spaces") != 0) return 6;
    const HANDLE file = CreateFileA("C:\\launched.txt", GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE) return 7;
    CloseHandle(file);
    return 0;
}

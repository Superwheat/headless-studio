/* A program finds the files that came with it in upper and lower case (patch 0045): Studio asks for mtrl_Asphalt.png and
 * has mtrl_asphalt.png. Everywhere else on the Linux drive two names that differ in that are two files. The program makes
 * both in its own folder and in FOLDER, a folder of a person's. 1 if a name is found that should not be, or the other way.
 *   x86_64-w64-mingw32-gcc -O2 -o names.exe names.c
 *   wine names.exe Z:\tmp\folder */
#include <windows.h>
#include <stdio.h>
#include <string.h>

static int look(const char *folder, int any)
{
    static const char *names[] = {"names-Test\\One.txt", "names-test\\One.txt", "names-Test\\ONE.txt", "NAMES-TEST\\one.TXT"};
    char path[MAX_PATH];
    int i, bad = 0;

    snprintf(path, sizeof(path), "%s\\names-Test", folder);
    CreateDirectoryA(path, NULL);
    for (i = 0; i < 4; i++)
    {
        HANDLE file;
        int found, listed;
        snprintf(path, sizeof(path), "%s\\%s", folder, names[i]);
        file = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, i ? OPEN_EXISTING : CREATE_ALWAYS, 0, NULL);
        found = file != INVALID_HANDLE_VALUE;
        if (found) CloseHandle(file);
        listed = GetFileAttributesA(path) != INVALID_FILE_ATTRIBUTES;
        printf("%s: %s, %s\n", path, found ? "opened" : "not there", listed ? "listed" : "not listed");
        bad |= found != (any || !i) || listed != found;
    }
    snprintf(path, sizeof(path), "%s\\names-Test\\One.txt", folder);
    DeleteFileA(path);
    *strrchr(path, '\\') = 0;
    RemoveDirectoryA(path);
    return bad;
}

int main(int argc, char **argv)
{
    char own[MAX_PATH];

    GetModuleFileNameA(NULL, own, sizeof(own));
    *strrchr(own, '\\') = 0;
    return look(own, 1) | look(argv[1], 0);
}

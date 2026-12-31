/* The standalone engine's Windows session, built inside Wine under its LGPL.
 * The loader starts us once per server and waits on __wineboot_event. Keep that
 * event open until the last program exits, including test servers and players. */
#include "../wineboot/wineboot.c"

extern RPC_STATUS RPCSS_Initialize(void);
extern NTSTATUS CDECL wine_load_driver( const WCHAR *name );
extern NTSTATUS CDECL wine_ntoskrnl_main_loop( HANDLE stop );

static DWORD WINAPI devices( void *stop )
{
    return wine_ntoskrnl_main_loop( stop );
}

static BOOL install( HINF inf, const WCHAR *section )
{
    void *context = SetupInitDefaultQueueCallback( NULL );
    BOOL ok = SetupInstallFromInfSectionW( NULL, inf, section, SPINST_ALL, NULL, NULL, SP_COPY_NEWER,
                                           SetupDefaultQueueCallbackW, context, NULL, NULL );
    SetupTermDefaultQueueCallback( context );
    return ok;
}

/* A drive and a network interface are the only devices Studio needs. Load
 * their drivers directly instead of installing and starting NT services. */
static BOOL start_runtime(void)
{
    WCHAR *path = get_wine_inf_path();
    struct _stat st;
    HINF inf = NULL;
    HKEY key;
    BOOL ok = FALSE;

    if (!path || _wstat( path, &st )) goto done;
    if (update_timestamp( _wgetenv(L"WINECONFIGDIR"), st.st_mtime ) || prefix_needs_update())
    {
        inf = SetupOpenInfFileW( path, NULL, INF_STYLE_WIN4, NULL );
        if (inf == INVALID_HANDLE_VALUE || !install( inf, L"PreInstall.ntamd64" )) goto done;
    }

    if (RegCreateKeyW( HKEY_LOCAL_MACHINE, L"System\\CurrentControlSet\\Services\\MountMgr", &key )) goto done;
    RegCloseKey( key );
    if (wine_load_driver( L"\\Driver\\mountmgr" )) goto done;
    if (inf)
    {
        if (!install( inf, L"DefaultInstall.ntamd64" ) || !install( inf, L"BaseInstall" )) goto done;
        update_user_profile();
    }
    if (RegCreateKeyW( HKEY_LOCAL_MACHINE, L"System\\CurrentControlSet\\Services\\nsiproxy", &key )) goto done;
    RegCloseKey( key );
    ok = !wine_load_driver( L"\\Driver\\nsiproxy" );
done:
    if (inf && inf != INVALID_HANDLE_VALUE) SetupCloseInfFile( inf );
    free( path );
    return ok;
}

int __cdecl main(void)
{
    UNICODE_STRING name = RTL_CONSTANT_STRING( L"\\KernelObjects\\__wineboot_event" );
    OBJECT_ATTRIBUTES attr;
    HANDLE ready, stop, thread;

    InitializeObjectAttributes( &attr, &name, 0, NULL, NULL );
    if (NtOpenEvent( &ready, EVENT_MODIFY_STATE, &attr )) return 1;
    if (NtSetInformationProcess( GetCurrentProcess(), ProcessWineMakeProcessSystem, &stop, sizeof(stop) ))
        return 1;

    machines[0].Machine = IMAGE_FILE_MACHINE_AMD64;
    machines[0].Native = TRUE;
    create_user_shared_data();
    create_hardware_registry_keys();
    create_dynamic_registry_keys();
    create_computer_name_keys();
    if (RPCSS_Initialize() || !(thread = CreateThread( NULL, 0, devices, stop, 0, NULL ))) return 1;
    if (!start_runtime())
    {
        ERR( "Failed to start Studio's runtime in %s\n", debugstr_w(prettyprint_configdir()) );
        return 1;
    }
    create_volatile_environment_registry_key();
    create_known_dlls();
    initialize_internet();
    create_sqmclient_registry_key();

    SetEvent( ready );
    WaitForSingleObject( thread, INFINITE );
    return 0;
}

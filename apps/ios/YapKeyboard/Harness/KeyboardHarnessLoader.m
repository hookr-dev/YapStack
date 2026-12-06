#if DEBUG
extern void yap_keyboard_harness_install(void);

__attribute__((constructor)) static void yap_keyboard_harness_load(void) {
    yap_keyboard_harness_install();
}
#endif

#include <Carbon/Carbon.h>
#include <stdio.h>

static void pstr(CFStringRef s) {
    if (!s) { printf("<nil>"); return; }
    char buf[512];
    if (CFStringGetCString(s, buf, sizeof buf, kCFStringEncodingUTF8)) printf("%s", buf);
    else printf("<unprintable>");
}
static void pval(TISInputSourceRef src, CFStringRef key) {
    CFTypeRef v = TISGetInputSourceProperty(src, key);
    if (!v) { printf("<nil>"); return; }
    if (CFGetTypeID(v) == CFStringGetTypeID()) pstr((CFStringRef)v);
    else if (CFGetTypeID(v) == CFBooleanGetTypeID()) printf("%s", CFBooleanGetValue((CFBooleanRef)v) ? "true" : "false");
    else printf("<type %lu>", (unsigned long)CFGetTypeID(v));
}
static void dump(TISInputSourceRef src) {
    printf("id="); pval(src, kTISPropertyInputSourceID);
    printf("\n  type="); pval(src, kTISPropertyInputSourceType);
    printf("\n  asciiCapable="); pval(src, kTISPropertyInputSourceIsASCIICapable);
    printf("\n  enabled="); pval(src, kTISPropertyInputSourceIsEnabled);
    printf("\n  bundle="); pval(src, kTISPropertyBundleID);
    printf("\n");
}
int main(void) {
    const char *want[] = {"com.apple.inputmethod.SCIM", "com.tencent.inputmethod.wetype", "com.apple.keylayout.US", "com.apple.inputmethod.Japanese"};
    CFArrayRef list = TISCreateInputSourceList(NULL, true);
    CFIndex n = CFArrayGetCount(list);
    for (CFIndex i = 0; i < n; i++) {
        TISInputSourceRef src = (TISInputSourceRef)CFArrayGetValueAtIndex(list, i);
        CFStringRef id = TISGetInputSourceProperty(src, kTISPropertyInputSourceID);
        if (!id) continue;
        char buf[512];
        if (!CFStringGetCString(id, buf, sizeof buf, kCFStringEncodingUTF8)) continue;
        for (size_t k = 0; k < sizeof(want)/sizeof(want[0]); k++) {
            if (strncmp(buf, want[k], strlen(want[k])) == 0) { dump(src); break; }
        }
    }
    printf("=== current ===\n");
    TISInputSourceRef cur = TISCopyCurrentKeyboardInputSource();
    dump(cur);
    printf("=== constants ===\nTISInputMode="); pstr(kTISTypeKeyboardInputMode);
    printf("\nTISKeyboardLayout="); pstr(kTISTypeKeyboardLayout);
    printf("\nTISInputMethodWithoutModes="); pstr(kTISTypeKeyboardInputMethodWithoutModes);
    printf("\n");
    return 0;
}

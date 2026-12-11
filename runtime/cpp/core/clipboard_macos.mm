// macOS clipboard backend: NSPasteboard exposes HTML as public.html and the
// plain-text companion as public.utf8-plain-text. Keeping the pair on one
// pasteboard item lets rich and plain editors paste the same copy.
#include "clipboard_native_macos.h"

#if defined(__APPLE__)

#import <AppKit/AppKit.h>

#include "clipboard_html.h"

#include <string>

namespace morph
{

namespace clipboard_native
{

namespace
{

std::string to_std_string(NSString* value)
{
    if (value == nil)
    {
        return std::string();
    }
    const char* utf8 = [value UTF8String];
    return utf8 ? std::string(utf8) : std::string();
}

NSString* to_ns_string(const std::string& value)
{
    return [[NSString alloc] initWithBytes:value.data()
                                    length:value.size()
                                  encoding:NSUTF8StringEncoding];
}

void release_object(id object)
{
#if !__has_feature(objc_arc)
    [object release];
#else
    (void)object;
#endif
}

bool write_text(const std::string& text)
{
    @autoreleasepool
    {
        NSPasteboard* pasteboard = [NSPasteboard generalPasteboard];
        NSString* value = to_ns_string(text);
        [pasteboard clearContents];
        const BOOL ok = [pasteboard setString:value forType:NSPasteboardTypeString];
        release_object(value);
        return ok == YES;
    }
}

bool write_html(const std::string& html, const std::string& plain)
{
    @autoreleasepool
    {
        NSPasteboard* pasteboard = [NSPasteboard generalPasteboard];
        NSString* html_value = to_ns_string(html);
        NSString* text_value =
            to_ns_string(plain.empty() ? clipboard_html::to_text(html) : plain);
        [pasteboard clearContents];
        BOOL ok = [pasteboard setString:html_value forType:NSPasteboardTypeHTML];
        ok = [pasteboard setString:text_value forType:NSPasteboardTypeString] && ok;
        release_object(html_value);
        release_object(text_value);
        return ok == YES;
    }
}

std::string read_text()
{
    @autoreleasepool
    {
        NSPasteboard* pasteboard = [NSPasteboard generalPasteboard];
        NSString* value = [pasteboard stringForType:NSPasteboardTypeString];
        if (value != nil)
        {
            return to_std_string(value);
        }
        value = [pasteboard stringForType:NSPasteboardTypeHTML];
        return value != nil ? clipboard_html::to_text(to_std_string(value)) : std::string();
    }
}

std::string read_html()
{
    @autoreleasepool
    {
        NSPasteboard* pasteboard = [NSPasteboard generalPasteboard];
        return to_std_string([pasteboard stringForType:NSPasteboardTypeHTML]);
    }
}

bool has_html()
{
    @autoreleasepool
    {
        NSPasteboard* pasteboard = [NSPasteboard generalPasteboard];
        return [pasteboard availableTypeFromArray:@[ NSPasteboardTypeHTML ]] != nil;
    }
}

} // namespace

void install()
{
    clipboard_detail::set_backend({write_text, read_text, write_html, read_html, has_html});
}

} // namespace clipboard_native

} // namespace morph

#endif

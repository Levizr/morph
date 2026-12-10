#include "dialog_native_macos.h"
#include "dialog.h"
#include "dialog_filter.h"

#import <Cocoa/Cocoa.h>

#include <string>
#include <vector>

// macOS dialog backend: AppKit's NSOpenPanel/NSSavePanel for file selection
// and NSAlert for message, confirm, and prompt. Calls run on the main thread
// while the app's GLFW event loop is inside a handler.
namespace morph
{

namespace dialog_native
{

namespace
{

NSString* ns_string(const std::string& value)
{
    NSString* text = [NSString stringWithUTF8String:value.c_str()];
    return text ? text : @"";
}

std::string utf8(NSString* value)
{
    if (value == nil)
    {
        return {};
    }
    const char* text = [value UTF8String];
    return text ? std::string(text) : std::string();
}

void activate_app()
{
    if (NSApp == nil)
    {
        return;
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    [NSApp activateIgnoringOtherApps:YES];
#pragma clang diagnostic pop
}

void set_allowed_types(NSSavePanel* panel, const std::string& filter)
{
    const std::vector<std::string> extensions =
        detail::filter_extensions(detail::parse_filter(filter));
    if (extensions.empty())
    {
        return;
    }
    NSMutableArray<NSString*>* types = [NSMutableArray arrayWithCapacity:extensions.size()];
    for (const std::string& extension : extensions)
    {
        [types addObject:ns_string(extension)];
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    [panel setAllowedFileTypes:types];
#pragma clang diagnostic pop
}

NSAlert* make_alert(const std::string& title, const std::string& text)
{
    NSAlert* alert = [[NSAlert alloc] init];
    if (!title.empty())
    {
        [alert setMessageText:ns_string(title)];
        if (!text.empty())
        {
            [alert setInformativeText:ns_string(text)];
        }
    }
    else
    {
        [alert setMessageText:ns_string(text)];
    }
    return alert;
}

// The app compiles without ARC, so owned AppKit objects need an explicit
// release. Guard the call so enabling ARC later stays valid.
void release_object(id object)
{
#if defined(__has_feature)
#if __has_feature(objc_arc)
    (void)object;
#else
    [object release];
#endif
#else
    [object release];
#endif
}

} // namespace

bool available()
{
    return NSApp != nil;
}

std::string open_file(const std::string& title, const std::string& filter)
{
    @autoreleasepool
    {
        NSOpenPanel* panel = [NSOpenPanel openPanel];
        [panel setCanChooseFiles:YES];
        [panel setCanChooseDirectories:NO];
        [panel setAllowsMultipleSelection:NO];
        if (!title.empty())
        {
            [panel setTitle:ns_string(title)];
        }
        set_allowed_types(panel, filter);
        activate_app();
        if ([panel runModal] != NSModalResponseOK)
        {
            return {};
        }
        return utf8([[panel URL] path]);
    }
}

std::string save_file(const std::string& title, const std::string& default_name)
{
    @autoreleasepool
    {
        NSSavePanel* panel = [NSSavePanel savePanel];
        [panel setCanCreateDirectories:YES];
        if (!title.empty())
        {
            [panel setTitle:ns_string(title)];
        }
        if (!default_name.empty())
        {
            NSString* name = [ns_string(default_name) stringByExpandingTildeInPath];
            if ([name containsString:@"/"])
            {
                NSString* directory = [name stringByDeletingLastPathComponent];
                [panel setDirectoryURL:[NSURL fileURLWithPath:directory]];
                [panel setNameFieldStringValue:[name lastPathComponent]];
            }
            else
            {
                [panel setNameFieldStringValue:name];
            }
        }
        activate_app();
        if ([panel runModal] != NSModalResponseOK)
        {
            return {};
        }
        return utf8([[panel URL] path]);
    }
}

bool show_message(const std::string& title, const std::string& text)
{
    @autoreleasepool
    {
        NSAlert* alert = make_alert(title, text);
        [alert addButtonWithTitle:@"OK"];
        activate_app();
        const NSInteger response = [alert runModal];
        release_object(alert);
        return response == NSAlertFirstButtonReturn;
    }
}

bool show_confirm(const std::string& title, const std::string& text)
{
    @autoreleasepool
    {
        NSAlert* alert = make_alert(title, text);
        [alert addButtonWithTitle:@"Yes"];
        [alert addButtonWithTitle:@"No"];
        activate_app();
        const NSInteger response = [alert runModal];
        release_object(alert);
        return response == NSAlertFirstButtonReturn;
    }
}

std::string show_prompt(const std::string& title, const std::string& text,
                        const std::string& default_value)
{
    @autoreleasepool
    {
        NSAlert* alert = make_alert(title, text);
        NSTextField* field = [[NSTextField alloc] initWithFrame:NSMakeRect(0, 0, 300, 24)];
        [field setStringValue:ns_string(default_value)];
        [alert setAccessoryView:field];
        [alert addButtonWithTitle:@"OK"];
        [alert addButtonWithTitle:@"Cancel"];
        [[alert window] setInitialFirstResponder:field];
        activate_app();
        const NSInteger response = [alert runModal];
        std::string result;
        if (response == NSAlertFirstButtonReturn)
        {
            result = utf8([field stringValue]);
        }
        release_object(alert);
        release_object(field);
        return result;
    }
}

void install()
{
    morph::dialog::set_backend({available, open_file, save_file, show_message, show_confirm,
                                show_prompt});
}

} // namespace dialog_native

} // namespace morph

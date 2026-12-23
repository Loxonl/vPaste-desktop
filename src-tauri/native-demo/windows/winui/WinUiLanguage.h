#pragma once
#include <map>
#include <string>
#include <string_view>

namespace vpaste::winui {
// The response handler and all controls run on the panel UI thread.
inline thread_local std::map<std::wstring, std::wstring, std::less<>> translations;

inline const wchar_t *Localized(const wchar_t *english) {
    const auto found = translations.find(std::wstring_view{english});
    return found == translations.end() ? english : found->second.c_str();
}

inline std::wstring FormatLabel(const wchar_t *english, std::wstring_view token, std::wstring_view value) {
    std::wstring text{Localized(english)};
    const auto offset = text.find(token);
    if (offset != std::wstring::npos) text.replace(offset, token.size(), value);
    return text;
}
}

#pragma once
#include <map>
#include <string>
#include <string_view>
#include <utility>

namespace vpaste::winui {
using Translations = std::map<std::wstring, std::wstring, std::less<>>;
// The response handler and all controls run on the panel UI thread.
// English source text is the key, so an empty table means English.
inline thread_local Translations translations;
inline thread_local unsigned languageRevision = 0;

inline bool SetTranslations(Translations labels) {
    if (labels == translations) return false;
    translations.swap(labels);
    ++languageRevision;
    return true;
}

// Pass `english` only when the key is not the English text itself.
inline const wchar_t *Localized(const wchar_t *key, const wchar_t *english = nullptr) {
    const auto found = translations.find(std::wstring_view{key});
    return found != translations.end() ? found->second.c_str() : english ? english : key;
}

inline std::wstring FormatLabel(const wchar_t *english, std::wstring_view token, std::wstring_view value) {
    std::wstring text{Localized(english)};
    const auto offset = text.find(token);
    if (offset != std::wstring::npos) text.replace(offset, token.size(), value);
    return text;
}

#ifdef _DEBUG
// Self-tests switch the shared table and must hand it back.
struct LanguageScope {
    Translations previous = translations;
    ~LanguageScope() { SetTranslations(std::move(previous)); }
};
#endif
}

//! Reader's watch UI. Only the selected strings are linked into the app.

const fn text(en: &'static str, ru: &'static str) -> &'static str {
    if cfg!(feature = "locale-ru") { ru } else { en }
}

// Library and reading
pub const NO_DOCUMENTS: &str = text("No documents", "Нет документов");
pub const DOCUMENTS: &str = text("Documents · ", "Документы · ");
pub const APP_TITLE: &str = "FMC Reader";
pub const CREDIT_WITH: &str = "With";
pub const CREDIT_BY: &str = "by. @lava_frai";
pub const EMPTY: &str = text("Empty", "Пусто");
pub const NEW: &str = text("New", "Новое");
pub const AT_START: &str = text("At start", "Начало");
pub const FINISHED: &str = text("Finished", "Прочитано");
pub const EMPTY_DOCUMENT: &str = text("Empty document", "Документ пуст");
pub const OPENING: &str = text("Opening…", "Открываю…");
pub const SAVED: &str = text("Saved", "Сохранено");
pub const MENU: &str = text("Menu · ", "Меню · ");
pub const LIBRARY: &str = text("Library", "В библиотеку");
pub const TEXT_SIZE: &str = text("Text size", "Размер текста");
pub const TEXT_SETTINGS: &str = text("Text & format", "Текст и формат");
pub const PLAIN_TEXT: &str = text("Plain text", "Без разметки");
pub const MARKDOWN: &str = "Markdown";
pub const LINK_TARGET: &str = text("Link destination", "Адрес ссылки");
pub const CLOSE: &str = text("Close", "Закрыть");
pub const GO_TO_START: &str = text("Go to start", "В начало");
pub const KEEP_BOOKMARKS: &str = text("Keeps your bookmarks · ", "Закладки сохранятся · ");
pub const CONFIRM_START: &str = text("Go to start?", "Перейти в начало?");

// Document navigation
use watch_keyboard::Layout;
#[cfg(feature = "locale-ru")]
pub const SEARCH_LAYOUTS: &[Layout] = &[Layout::RUSSIAN, Layout::ENGLISH, Layout::NUMERIC];
#[cfg(not(feature = "locale-ru"))]
pub const SEARCH_LAYOUTS: &[Layout] = &[Layout::ENGLISH, Layout::NUMERIC];

pub const SEARCH: &str = text("Search", "Поиск");
pub const SEARCH_UP: &str = text("Searching above", "Ищу выше");
pub const SEARCH_DOWN: &str = text("Searching below", "Ищу ниже");
pub const NO_MATCHES: &str = text("No matches", "Совпадений нет");
pub const NO_MORE_UP: &str = text("No more above", "Выше больше нет");
pub const NO_MORE_DOWN: &str = text("No more below", "Ниже больше нет");
pub const PAUSED: &str = text("Paused", "Пауза");
pub const RESUME: &str = text("Resume", "Продолжить");
pub const READ: &str = text("Read", "Читать");
pub const FIND_LINK: &str = text("Finding destination", "Ищу раздел");
pub const LINK_MISSING: &str = text("Target not found", "Цель не найдена");
pub const CHOOSE_TARGET: &str = text("Choose document", "Выберите документ");
pub const PARTIAL_LIST: &str = text("Incomplete list", "Список неполный");

// Bookmarks
pub const BOOKMARKS: &str = text("Bookmarks", "Закладки");
pub const NO_BOOKMARKS: &str = text("No bookmarks", "Нет закладок");
pub const IN_DOCUMENT: &str = text("in this document", "в этом документе");
pub const BACK_TO_MENU: &str = text("Back to menu", "К меню");
pub const NO_TEXT: &str = text("No text", "Нет текста");
pub const BOOKMARKED: &str = text("Bookmarked", "Отмечено");
pub const BOOKMARK_LIMIT: &str = text("Limit reached", "Нет мест");
pub const ADD: &str = text("Add", "Добавить");
pub const BOOKMARK: &str = text("bookmark", "закладку");
pub const GO_TO_BOOKMARK: &str = text("Go to bookmark", "Перейти");
pub const CONFIRM_REMOVE: &str = text("Remove bookmark?", "Удалить закладку?");
pub const REMOVE: &str = text("Remove", "Удалить");
pub const BLANK_LINE: &str = text("Blank line", "Пустая строка");

// Document details and deletion
pub const DOCUMENT_INFO: &str = text("Document info", "О документе");
pub const CRC32: &str = "CRC32";
pub const SHA_PREFIX: &str = text("SHA-256 prefix", "SHA-256 · начало");
pub const ID: &str = "ID";
pub const DOCUMENT_SIZE: &str = text("Document size", "Размер документа");
pub const BYTE_OFFSET: &str = text("Byte offset", "Позиция в байтах");
pub const DOCUMENT: &str = text("document", "документ");
pub const DELETE: &str = text("Delete", "Удалить");
pub const CONFIRM_DELETE: &str = text("Delete document?", "Удалить документ?");
pub const CANNOT_UNDO: &str = text("This cannot be undone · ", "Отменить нельзя · ");

// Connection and transfers
pub const DOCUMENT_ACCESS: &str = text("Document access", "Доступ к документам");
pub const CHECK_CODE: &str = text("Check that the codes match", "Сверьте код на ПК");
pub const ALLOW: &str = text("Allow", "Разрешить");
pub const SYNC: &str = text("Sync", "Синхронизация");
pub const CONNECTED: &str = text("PC connected", "Компьютер подключён");
pub const TRANSFER: &str = text("Transfer · ", "Передача · ");
pub const RECEIVING: &str = text("Receiving from PC", "Приём с ПК");
pub const SENDING: &str = text("Sending to PC", "Передача на ПК");
pub const RECEIVED: &str = text("100% received", "Получено 100%");
pub const WAITING: &str = text("Waiting for PC", "Ожидание ПК");
pub const NOT_SAVED_YET: &str = text("Not saved yet", "Ещё не сохранено");
pub const CONFIRM_DISCONNECT: &str = text("Disconnect from PC?", "Отключиться от ПК?");
pub const END_SESSION: &str = text("This will end the session", "Сеанс будет завершён");
pub const DISCONNECT: &str = text("Disconnect", "Отключиться");

// Navigation and errors
pub const BACK: &str = text("Back", "Назад");
pub const CANCEL: &str = text("Cancel", "Отмена");
pub const NOT_SAVED: &str = text("Changes not saved", "Изменения не сохранены");
pub const DISCARD: &str = text("Discard", "Выйти");
pub const RETRY: &str = text("Retry", "Повторить");
pub const OUT_OF_MEMORY: &str = text("Out of memory", "Не хватает памяти");
pub const MISSING_GLYPH: &str = text("Missing character", "Нет символа");
pub const READ_ERROR: &str = text("Read error", "Ошибка чтения");
pub const FONT_ERROR: &str = text("Font error", "Ошибка шрифта");
pub const STORAGE_FULL: &str = text("Storage full", "Нет места");
pub const BUSY: &str = text("Storage busy", "Хранилище занято");
pub const PENDING_UPDATE: &str = text("Unfinished upload", "Загрузка прервана");
pub const RESUME_ON_PC: &str = text("Resume on PC or run", "Продолжите на ПК или");
pub const DAMAGED_EDITS: &str = text("Unreadable edits", "Ошибка отметок");
pub const EXPORT_BASE: &str = text("Save original on PC", "Сохраните оригинал на ПК");
pub const TASK_FAILED: &str = text("Checkbox not saved", "Отметка не сохранена");
pub const PATCH_LIMIT: &str = text("Edit limit reached", "Лимит отметок");
pub const MERGE_ON_PC: &str = text("Merge edits on PC", "Объедините правки на ПК");
pub const CORRUPT: &str = text("Corrupt data", "Данные повреждены");
pub const CONFLICT: &str = text("Document changed", "Документ изменён");
pub const STORAGE_ERROR: &str = text("Storage error", "Ошибка хранилища");
pub const LIBRARY_ERROR: &str =
    text("Storage error. Reopen Reader", "Сбой чтения. Откройте заново");
pub const TITLE_ERROR: &str = text("Title unavailable", "Название недоступно");
pub const TITLE_TOO_LONG: &str = text("Title too long", "Слишком длинное имя");

// CLI syntax is the same in both locales.
pub const ABORT_UPLOAD: &str = "reader-cli abort";
pub const GET_DOCUMENT: &str = "reader-cli get ";
pub const BASE_OUTPUT: &str = " --base -o doc";

// Numbers and units. Suffixes include the space after the value.
pub const DECIMAL: &str = text(".", ",");
pub const BELOW_TENTH: &str = text("<0.1", "<0,1");
pub const BELOW_PERCENT: &str = "<1%";
pub const PERCENT: &str = "%";
pub const PERCENT_SEPARATOR: &str = "% · ";
pub const CODE_SEPARATOR: &str = "· ";
pub const SETTING_SEPARATOR: &str = " · ";
pub const SLASH: &str = " / ";
pub const ELLIPSIS: &str = "…";
pub const OF: &str = text(" of ", " из ");
pub const PIXELS: &str = " px";
pub const BYTES: &str = text(" B", " Б");
pub const KIB: &str = text(" KiB", " КиБ");
pub const MIB: &str = text(" MiB", " МиБ");
pub const KIB_PER_SEC: &str = text(" KiB/s", " КиБ/с");
pub const BYTES_PER_SEC: &str = text(" B/s", " Б/с");

#[cfg(not(target_os = "none"))]
pub const HOST_NOTICE: &str = text(
    "Reader runs on CMF Watch Pro 2. Use reader-cli on the desktop.",
    "Reader работает на CMF Watch Pro 2. На компьютере используйте reader-cli.",
);

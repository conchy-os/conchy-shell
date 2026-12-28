//! The interface language is fixed at login, like the child process environment.
use std::sync::LazyLock;

pub fn russian() -> bool {
    static RU: LazyLock<bool> = LazyLock::new(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .is_some_and(|s| s.split(['_', '.', '@']).next() == Some("ru"))
    });
    *RU
}

pub fn tr(en: &'static str, ru: &'static str) -> &'static str {
    if russian() { ru } else { en }
}

/// Translate only static interface copy, never filenames or user content.
pub fn text(key: &'static str) -> &'static str {
    if !russian() {
        return key;
    }
    match key {
        "AC" => "Сеть",
        "About System" => "О системе",
        "Actions" => "Действия",
        "Active window" => "Активное окно",
        "Add" => "Добавить",
        "Add a VPN profile" => "Добавить профиль VPN",
        "Add layout…" => "Добавить раскладку…",
        "Always" => "Всегда",
        "Appearance" => "Внешний вид",
        "Apply" => "Применить",
        "Apply a wallpaper to generate one" => "Выберите обои для создания темы",
        "Ask" => "Спрашивать",
        "Back" => "Назад",
        "Bar" => "Панель",
        "Bar layout" => "Компоновка панели",
        "Bar widgets" => "Виджеты панели",
        "Battery" => "Батарея",
        "Bluetooth Device" => "Устройство Bluetooth",
        "Border" => "Граница",
        "Bottom" => "Снизу",
        "CPU" => "ЦП",
        "Calculator" => "Калькулятор",
        "Calendar" => "Календарь",
        "Cam" => "Камера",
        "Cancel" => "Отмена",
        "Caps Lock key" => "Клавиша Caps Lock",
        "Center" => "По центру",
        "Charging" => "Зарядка",
        "Classic" => "Классика",
        "Clear" => "Очистить",
        "Clipboard" => "Буфер обмена",
        "Clock" => "Часы",
        "Close" => "Закрыть",
        "Color" => "Цвет",
        "Connect" => "Подключить",
        "Connect VPN" => "Подключить VPN",
        "Connected" => "Подключено",
        "Connection failed" => "Ошибка подключения",
        "Control center" => "Центр управления",
        "Controls whether conchy-wm saves and restores workspaces, column widths, and apps" => {
            "Открывать приложения на прежних рабочих столах"
        }
        "Default" => "По умолчанию",
        "Default applications" => "Приложения по умолчанию",
        "Delete" => "Удалить",
        "Desktop" => "Рабочий стол",
        "Desktop themes and colors" => "Темы и цвета рабочего стола",
        "Direct" => "Напрямую",
        "Disabled" => "Отключено",
        "Disconnect" => "Отключить",
        "Disconnect VPN" => "Отключить VPN",
        "Disconnected" => "Отключено",
        "Displays & Monitors" => "Экраны",
        "Dock" => "Док",
        "Dots" => "Точки",
        "Edit" => "Изменить",
        "Enabled" => "Включено",
        "End" => "Конец",
        "Expand" => "Растяжка",
        "Expanding spacer" => "Гибкий отступ",
        "File manager (conchy-files) view, panel, terminal, and cache settings" => {
            "Вид, панель, терминал и кеш"
        }
        "Files" => "Файлы",
        "Font size" => "Размер шрифта",
        "Fonts" => "Шрифты",
        "Forget network" => "Забыть сеть",
        "Frame" => "Рамка",
        "Fully charged" => "Заряжено",
        "Global" => "Глобальный",
        "Group with previous" => "Объединить с предыдущим",
        "Headphones" => "Наушники",
        "Height" => "Высота",
        "Hibernate" => "Гибернация",
        "Hot reload" => "Автообновление",
        "Idle" => "Неактивно",
        "In use" => "Активно",
        "Input" => "Ввод",
        "Keyboard" => "Клавиатура",
        "Keyboard layout" => "Раскладка",
        "Keyboard shortcuts" => "Быстрые клавиши",
        "Keys" => "Клавиши",
        "Launcher" => "Поиск и запуск",
        "Layout" => "Компоновка",
        "Layouts" => "Раскладки",
        "Layouts, switching keys, repeat delay and rate" => {
            "Раскладки, переключение и повтор клавиш"
        }
        "Left" => "Слева",
        "Line" => "Линия",
        "Location" => "Расположение",
        "Manage" => "Управление",
        "Margin" => "Поля",
        "Media" => "Медиа",
        "Memory" => "Память",
        "Mic" => "Микр.",
        "Minimal" => "Минимал",
        "Monospace" => "Моноширинный шрифт",
        "Mouse" => "Мышь",
        "Mouse & Touchpad" => "Мышь и тачпад",
        "Move down" => "Опустить",
        "Muted" => "Выкл",
        "Narrower" => "У́же",
        "Natural scrolling" => "Естественная прокрутка",
        "Network" => "Сеть",
        "Network & Wi-Fi" => "Сеть и Wi-Fi",
        "Night" => "Ночь",
        "Night light" => "Ночной свет",
        "No VPN profiles" => "Нет профилей VPN",
        "No battery" => "Без батареи",
        "No input" => "Нет входа",
        "No networks found" => "Нет доступных сетей",
        "No paired devices" => "Нет сопряжённых устройств",
        "None" => "Нет",
        "Notifications" => "Уведомления",
        "Off" => "Выкл",
        "Off disables layout restore; Ask prompts on startup; Always launches automatically" => {
            "Когда возвращать окна предыдущего сеанса"
        }
        "On" => "Вкл",
        "On Battery" => "От батареи",
        "On-screen display" => "Индикаторы",
        "Opacity" => "Непрозрачность",
        "Open" => "Открыть",
        "Open in Panel" => "Открыть в панели",
        "Open in Viewer" => "Открыть для просмотра",
        "Open shortcuts" => "Открыть сочетания клавиш",
        "Open themes" => "Открыть темы",
        "Other applications" => "Другие приложения",
        "Other fonts" => "Другие шрифты",
        "Other types" => "Другие типы",
        "Output" => "Вывод",
        "Overview" => "Обзор",
        "Padding" => "Отступы",
        "Pair" => "Создать пару",
        "Paired" => "Сопряжено",
        "Panels" => "Панели",
        "Password" => "Пароль",
        "Personalization" => "Оформление",
        "Placement and sizes" => "Положение и размеры",
        "Plugged in" => "От сети",
        "Pointer speed, acceleration, scrolling and tap to click" => {
            "Скорость, ускорение, прокрутка и касания"
        }
        "Popup panels and menus" => "Всплывающие панели и меню",
        "Position" => "Положение",
        "Position and visibility" => "Положение и видимость",
        "Position, style and widgets" => "Положение, стиль и виджеты",
        "Power" => "Питание",
        "Power commands" => "Питание",
        "Power off" => "Выключить",
        "Profile" => "Профиль",
        "Profiles" => "Профили",
        "Reboot" => "Перезагрузить",
        "Refresh" => "Обновить",
        "Refresh rate" => "Частота обновления",
        "Reload on file change" => "Обновлять при изменении файла",
        "Remove" => "Удалить",
        "Remove device" => "Удалить устройство",
        "Reset layout" => "Сбросить компоновку",
        "Reset to defaults" => "Сбросить настройки",
        "Resolution" => "Разрешение",
        "Restore on login" => "Восстанавливать при входе",
        "Right" => "Справа",
        "Rotation" => "Поворот",
        "Routing Mode" => "Маршрутизация",
        "Rule" => "По правилам",
        "Rules" => "Правила",
        "Save" => "Сохранить",
        "Save and restore workspace columns and open applications" => {
            "Рабочие столы и открытые приложения"
        }
        "Saved network" => "Сохранённая сеть",
        "Scale" => "Масштаб",
        "Screen frame and borders" => "Рамка экрана и границы",
        "Scrolling" => "Прокрутка",
        "Search" => "Поиск",
        "Search settings…" => "Поиск по настройкам…",
        "Seconds conchy-wm holds workspace/column slots waiting for restored apps" => {
            "Сколько секунд сохранять место для приложения"
        }
        "Secured" => "Защищено",
        "Separator" => "Разделитель",
        "Server" => "Сервер",
        "Session Layout Restore" => "Восстановление сеанса",
        "Session restore" => "Восстановление сеанса",
        "Set Still" => "Без анимации",
        "Set with Motion" => "С анимацией",
        "Set Wallpaper" => "Установить обои",
        "Settings" => "Настройки",
        "Shortcuts" => "Сочетания клавиш",
        "Single row" => "В один ряд",
        "Size" => "Размер",
        "Sleep" => "Усыпить",
        "Slot reservation timeout" => "Ожидание запуска",
        "Sound & Audio" => "Звук",
        "Spacer" => "Отступ",
        "Speaker" => "Динамик",
        "Start" => "Начало",
        "Startup applications" => "Автозапуск",
        "Startup fetch, 3D Void logo, Starship prompt preset, and herdr auto-start" => {
            "Приветствие и оформление командной строки"
        }
        "Style" => "Стиль",
        "Super key" => "Клавиша Super",
        "Switch layouts with" => "Сочетание клавиш",
        "Switching" => "Переключение",
        "System" => "Система",
        "System info" => "Сведения о системе",
        "System tray" => "Системный лоток",
        "Tap to click" => "Касание для щелчка",
        "Terminal" => "Терминал",
        "Test latency" => "Проверить задержку",
        "The first layout is the one a session starts with" => {
            "Первая раскладка включается при входе"
        }
        "The keys that cycle through the layouts above" => "Переключает раскладки по порядку",
        "Theme" => "Тема",
        "Theme from wallpaper" => "Тема по обоям",
        "Themes" => "Темы",
        "Thickness" => "Толщина",
        "Top" => "Сверху",
        "Touchpad" => "Тачпад",
        "Transparent" => "Прозрачный",
        "Transport Mode" => "Режим транспорта",
        "Typing" => "Ввод текста",
        "Ungroup" => "Разгруппировать",
        "Uptime" => "Время работы",
        "Variants" => "Варианты",
        "Volume" => "Громкость",
        "Volume and brightness" => "Громкость и яркость",
        "Wallpaper" => "Обои",
        "Warm screen tint and sunrise/sunset schedule" => "Тёплый оттенок и расписание",
        "What the Caps Lock key does" => "Действие клавиши Caps Lock",
        "WiFi is off" => "Wi-Fi выключен",
        "Widget settings" => "Настройки виджетов",
        "Widgets" => "Виджеты",
        "Wider" => "Шире",
        "Width" => "Ширина",
        "Window size and search shortcuts" => "Размер окна и клавиши поиска",
        "Workspaces" => "Рабочие столы",
        "Wrong or missing password" => "Введите правильный пароль",
        "Add widget…" => "Добавить виджет…",
        "A light tap counts as a click; two fingers as a right click" => {
            "Касание двумя пальцами заменяет правый щелчок"
        }
        "Above" => "Сверху",
        "Acceleration" => "Ускорение",
        "Adaptive sync" => "Адаптивная синхронизация",
        "Add layout" => "Добавить раскладку",
        "Applies to GTK and Qt programs; the shell's own icons stay as they are" => {
            "Для приложений GTK и Qt"
        }
        "Arrangement" => "Расположение",
        "Below" => "Снизу",
        "Change font…" => "Выбрать шрифт…",
        "Changes apply at once; keep them within 15 seconds or they are undone" => {
            "Подтвердите изменения в течение 15 секунд, иначе вернутся прежние настройки"
        }
        "Choose variant…" => "Выбрать вариант…",
        "Clicking" => "Нажатия",
        "Content follows the fingers, like on a phone" => "Содержимое движется вслед за пальцами",
        "Content follows the wheel, like on a phone" => "Содержимое движется вслед за колесом",
        "Cursor" => "Курсор",
        "Default typeface for documents" => "Основной шрифт для чтения документов",
        "Delay" => "Задержка",
        "Disable while typing" => "Отключать при наборе",
        "Display on" => "Включить экран",
        "Display profiles" => "Профили экранов",
        "Document font" => "Шрифт документов",
        "Dots per inch fonts are drawn at in GTK 3 and X11 programs" => {
            "Плотность шрифтов в GTK 3 и X11"
        }
        "Equalizer" => "Эквалайзер",
        "Finger count" => "Число пальцев",
        "Flipped" => "Зеркально",
        "Focused display" => "Активный экран",
        "Font DPI" => "Плотность шрифтов",
        "Help" => "Справка",
        "How far a two-finger swipe scrolls" => "Расстояние при прокрутке двумя пальцами",
        "How far one wheel step scrolls" => "Расстояние за одно деление колеса",
        "How long a key is held before it starts repeating" => "Время до начала повтора",
        "How many characters a held key types per second" => "Количество символов в секунду",
        "How many times a second the picture is redrawn" => {
            "Число обновлений изображения в секунду"
        }
        "Icon theme" => "Тема значков",
        "Icons" => "Значки",
        "Ignore the touchpad while keys are pressed, so a palm does not move the pointer" => {
            "Защита от случайных касаний ладонью"
        }
        "In pixels; 24 is usual, 32 to 48 for high-resolution screens" => {
            "Обычно 24 пикселя, для экранов высокой плотности от 32 до 48"
        }
        "Interface font" => "Шрифт интерфейса",
        "Keep these settings" => "Сохранить настройки",
        "Key repeat" => "Автоповтор",
        "Left of" => "Слева от",
        "Left-handed" => "Для левшей",
        "Make text bigger or smaller everywhere without touching the screen's scale" => {
            "Размер текста независимо от масштаба экрана"
        }
        "Makes everything bigger on a dense screen. Fractions may blur older apps" => {
            "Дробный масштаб может снизить чёткость старых приложений"
        }
        "Menus, buttons and window titles in GTK programs" => "Меню, кнопки и заголовки окон GTK",
        "Microphone" => "Микрофон",
        "Monospace font" => "Моноширинный шрифт",
        "Move up" => "Поднять",
        "Movement" => "Движение",
        "Multiplies every font's size in GTK 4 and libadwaita programs" => {
            "Размер текста в GTK 4 и libadwaita"
        }
        "Name this setup…" => "Название профиля…",
        "Next variant" => "Следующий вариант",
        "No cursor themes were found." => "Темы курсора не найдены.",
        "No fonts found" => "Шрифты не найдены",
        "No icon themes were found." => "Темы значков не найдены.",
        "No profiles saved yet." => "Сохранённых профилей нет.",
        "Normal" => "Обычный",
        "Nothing" => "Нет действия",
        "Pad areas" => "Зоны",
        "Pick another language from the system's list" => "Выберите язык из списка",
        "Pointer" => "Указатель",
        "Pointer speed" => "Скорость указателя",
        "Press to click" => "Нажатие на тачпад",
        "Previous variant" => "Предыдущий вариант",
        "Programs that are already open may need a restart to pick the change up." => {
            "Чтобы увидеть изменения, откройте приложения заново."
        }
        "Rate" => "Частота",
        "Reading the current settings…" => "Загрузка настроек…",
        "Remove layout" => "Удалить раскладку",
        "Right of" => "Справа от",
        "Save as" => "Сохранить как",
        "Save current setup as a profile…" => "Сохранить текущие настройки как профиль…",
        "Save display profile" => "Сохранить профиль экрана",
        "Saved" => "Сохранённые",
        "Scroll speed" => "Скорость прокрутки",
        "Search fonts…" => "Поиск шрифтов…",
        "Search languages…" => "Поиск языков…",
        "Search variants…" => "Поиск вариантов…",
        "Services" => "Службы",
        "Size & orientation" => "Размер и ориентация",
        "Slower on the left, faster on the right" => "Вправо быстрее, влево медленнее",
        "Swap the left and right buttons" => "Поменять кнопки местами",
        "Tap and drag" => "Перетаскивание касанием",
        "Tap, then touch again and move to drag" => "Коснитесь дважды и переместите палец",
        "Taps, scrolling and speed of the built-in touchpad" => {
            "Касания, прокрутка и скорость встроенного тачпада"
        }
        "Terminals, code and anything that must line up" => "Терминалы, исходный код и таблицы",
        "Text" => "Текст",
        "Text scaling" => "Масштаб текста",
        "The compositor did not list the modes of this display." => "Список режимов недоступен.",
        "The compositor reported no video outputs." => "Экраны не найдены.",
        "The default layout. ← → change its variant." => {
            "Основная раскладка. Вариант меняется стрелками ← →."
        }
        "The fonts are not loaded yet" => "Шрифты загружаются",
        "The icon set programs draw their icons from" => "Набор значков для приложений",
        "The screen looks right: do not go back" => "Подтвердить текущий режим",
        "The screen waits for each frame: smoother games and video" => {
            "Синхронизация изображения с частотой кадров"
        }
        "The size of the picture in pixels; the largest is the sharpest" => {
            "Размер изображения в пикселях"
        }
        "This display does not support variable refresh rate." => {
            "Экран не поддерживает переменную частоту."
        }
        "This display is not connected any more" => "Экран отключён",
        "This is the only display on, so it cannot be turned off." => {
            "Единственный работающий экран нельзя выключить."
        }
        "Turn the display on to change its settings." => "Включите экран для настройки.",
        "Turn the picture for a screen that stands on its side" => {
            "Ориентация изображения на экране"
        }
        "Turn this screen off or back on" => "Управление питанием экрана",
        "Variable refresh rate" => "Переменная частота",
        "Web" => "Интернет",
        "What happens when a key is held down" => "Поведение при удержании клавиши",
        "Where this screen sits next to the others; the pointer crosses between them there" => {
            "Положение относительно других экранов"
        }
        "ms" => "мс",
        "per second" => "в секунду",
        _ => key,
    }
}

pub fn locale() -> chrono::Locale {
    if russian() {
        chrono::Locale::ru_RU
    } else {
        chrono::Locale::en_US
    }
}

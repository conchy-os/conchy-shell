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
        "Bar widgets" => "Виджеты панели",
        "Battery" => "Батарея",
        "Bluetooth Device" => "Устройство Bluetooth",
        "Border" => "Граница",
        "CPU" => "ЦП",
        "Calculator" => "Калькулятор",
        "Calendar" => "Календарь",
        "Cam" => "Камера",
        "Cancel" => "Отмена",
        "Caps Lock key" => "Клавиша Caps Lock",
        "Center" => "По центру",
        "Charging" => "Зарядка",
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
        "Edit" => "Изменить",
        "Enabled" => "Включено",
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
        "Layouts" => "Раскладки",
        "Layouts, switching keys, repeat delay and rate" => {
            "Раскладки, переключение и повтор клавиш"
        }
        "Location" => "Расположение",
        "Manage" => "Управление",
        "Media" => "Медиа",
        "Memory" => "Память",
        "Mic" => "Микр.",
        "Monospace" => "Моноширинный шрифт",
        "Mouse" => "Мышь",
        "Mouse & Touchpad" => "Мышь и тачпад",
        "Muted" => "Выкл",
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
        "Reset to defaults" => "Сбросить настройки",
        "Resolution" => "Разрешение",
        "Restore on login" => "Восстанавливать при входе",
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
        "Server" => "Сервер",
        "Session Layout Restore" => "Восстановление сеанса",
        "Session restore" => "Восстановление сеанса",
        "Set Wallpaper" => "Установить обои",
        "Settings" => "Настройки",
        "Shortcuts" => "Сочетания клавиш",
        "Size" => "Размер",
        "Sleep" => "Усыпить",
        "Slot reservation timeout" => "Ожидание запуска",
        "Sound & Audio" => "Звук",
        "Speaker" => "Динамик",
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
        "Touchpad" => "Тачпад",
        "Transport Mode" => "Режим транспорта",
        "Typing" => "Ввод текста",
        "Uptime" => "Время работы",
        "Variants" => "Варианты",
        "Volume" => "Громкость",
        "Volume and brightness" => "Громкость и яркость",
        "Wallpaper" => "Обои",
        "Warm screen tint and sunrise/sunset schedule" => "Тёплый оттенок и расписание",
        "What the Caps Lock key does" => "Действие клавиши Caps Lock",
        "WiFi is off" => "Wi-Fi выключен",
        "Width" => "Ширина",
        "Window size and search shortcuts" => "Размер окна и клавиши поиска",
        "Workspaces" => "Рабочие столы",
        "Wrong or missing password" => "Введите правильный пароль",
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

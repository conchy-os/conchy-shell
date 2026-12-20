use super::settings_form as rows;
use crate::language::tr;
use crate::launcher::content::{Detail, Item};
use conchy_config::{ast, parse_session_config, store::ConfigStore};
use gpui::{Context, Entity};
use ui::{Color, IconName};

const OPTIONS: [(&str, &str); 3] = [("", ""), ("en_US.UTF-8", "en"), ("ru_RU.UTF-8", "ru")];

#[derive(Default)]
pub struct LanguagePage {
    selected: usize,
    error: Option<String>,
}

fn persist(store: &ConfigStore, index: usize) -> anyhow::Result<()> {
    let (locale, lang) = OPTIONS[index];
    let mut doc = store.load_document("session")?;
    for (key, value) in [
        ("env.LANG", locale),
        ("env.LC_MESSAGES", locale),
        ("env.LC_TIME", locale),
        ("env.LANGUAGE", lang),
    ] {
        if index == 0 {
            ast::remove_value(&mut doc, key);
        } else {
            ast::set_value(&mut doc, key, value)?;
        }
    }
    store.save_document("session", &doc)
}

impl LanguagePage {
    pub fn new(_: &mut Context<Self>) -> Self {
        let mut page = Self::default();
        match ConfigStore::open(None)
            .load_document("session")
            .and_then(|d| parse_session_config(&d))
        {
            Ok(session) => {
                page.selected = OPTIONS
                    .iter()
                    .position(|(locale, _)| {
                        session.env.get("LC_MESSAGES").is_some_and(|v| v == locale)
                    })
                    .unwrap_or(0);
            }
            Err(e) => page.error = Some(e.to_string()),
        }
        page
    }
}

pub fn item(page: &Entity<LanguagePage>) -> Item {
    let page = page.clone();
    let title = tr("Language", "Язык");
    Item::new("language", title)
        .subtitle(tr("Desktop and applications", "Рабочий стол и приложения"))
        .icon(IconName::Languages)
        .keywords("language locale english russian язык русский английский интерфейс")
        .actions(super::system::edit())
        .detail(Detail::new().form(move |form, cx| {
            let this = page.read(cx);
            let owner = page.clone();
            let hint = tr(
                "Applies at next login. Keyboard layouts stay the same.",
                "Применится при следующем входе. Раскладки клавиатуры сохранятся.",
            );
            rows::title(form, title, hint);
            rows::choice(
                form,
                "interface-language",
                tr("Interface language", "Язык интерфейса"),
                tr("For this account", "Для этой учётной записи"),
                vec![
                    tr("System default", "Как в системе").into(),
                    "English".into(),
                    "Русский".into(),
                ],
                Some(this.selected),
                move |ix, cx| {
                    owner.update(cx, |p, cx| {
                        match persist(&ConfigStore::open(None), ix) {
                            Ok(()) => {
                                p.selected = ix;
                                p.error = None;
                            }
                            Err(e) => p.error = Some(e.to_string()),
                        }
                        cx.notify();
                    });
                },
                cx,
            );
            if let Some(e) = &this.error {
                rows::note(form, e.clone(), Color::Warning);
            }
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_preserves_unrelated_session_settings() {
        let root = std::env::temp_dir().join(format!("conchy-language-{}", std::process::id()));
        let store = ConfigStore::open(Some(root.clone()));
        store.set("session", "env.XCURSOR_SIZE", "24").unwrap();
        for index in [2, 1, 0] {
            persist(&store, index).unwrap();
            let session = parse_session_config(&store.load_document("session").unwrap()).unwrap();
            assert_eq!(session.env["XCURSOR_SIZE"], "24");
            assert_eq!(
                session
                    .env
                    .get("LC_MESSAGES")
                    .map(String::as_str)
                    .unwrap_or_default(),
                OPTIONS[index].0
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

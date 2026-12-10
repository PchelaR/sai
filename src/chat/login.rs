use crate::agent::Agent;
use crate::remote;

const CAPTURE: &str = include_str!("watch_login.sh");
const MAX_URL: usize = 4096;

pub fn url(container: &str, agent: Agent) -> Option<String> {
    let screen = remote::probe(CAPTURE, &[container, agent.name()])?;
    sign_in_url(&screen, agent.sign_in_pages())
}

fn sign_in_url(screen: &str, pages: &[&str]) -> Option<String> {
    let lines: Vec<&str> = screen.lines().map(str::trim).collect();
    for (index, line) in lines.iter().enumerate() {
        let Some(start) = line.char_indices().find_map(|(index, _)| {
            let boundary = line[..index]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace);
            (boundary && pages.iter().any(|page| line[index..].starts_with(page))).then_some(index)
        }) else {
            continue;
        };
        let first = &line[start..];
        let mut url: String = first.chars().take_while(|c| !c.is_whitespace()).collect();
        if url.len() == first.len() {
            for next in &lines[index + 1..] {
                if next.is_empty() || next.contains(char::is_whitespace) || next.starts_with("http")
                {
                    break;
                }
                url.push_str(next);
            }
        }
        if url.len() <= MAX_URL && url.chars().all(url_char) {
            return Some(url);
        }
    }
    None
}

fn url_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(character)
}

#[cfg(test)]
mod tests {
    use super::sign_in_url;

    const CLAUDE: &[&str] = &["https://claude.com/", "https://claude.ai/"];

    #[test]
    fn joins_a_url_split_over_lines() {
        let screen = " Browser didn't open? Use the URL below to sign in\n\n https://claude.com/cai/oauth/authorize?code=true&client_id=9d1c\n 2Fcode%2Fcallback&scope=org%3Acreate\n vacy_consents%3Awrite&state=dVNt\n\n Paste code here if prompted\n";
        assert_eq!(
            sign_in_url(screen, CLAUDE).as_deref(),
            Some(
                "https://claude.com/cai/oauth/authorize?code=true&client_id=9d1c2Fcode%2Fcallback&scope=org%3Acreatevacy_consents%3Awrite&state=dVNt"
            )
        );
    }

    #[test]
    fn opens_only_sign_in_pages() {
        assert_eq!(
            sign_in_url("visit https://evil.example/claude.com/", CLAUDE),
            None
        );
        assert_eq!(sign_in_url("no links here", CLAUDE), None);
        assert_eq!(
            sign_in_url("go to https://claude.ai/login now", CLAUDE).as_deref(),
            Some("https://claude.ai/login")
        );
    }

    #[test]
    fn rejects_urls_with_strange_characters() {
        assert_eq!(sign_in_url("https://claude.ai/a\"b", CLAUDE), None);
    }
}

//! Reminders and automations in Windows Task Scheduler, under \ClaudeVoice.
use anyhow::{Context, Result};
use common::disp::{Disp, empty, i, s};
use common::root;

const FOLDER: &str = r"\ClaudeVoice";

pub fn service() -> Result<Disp> {
    let t = Disp::create("Schedule.Service")?;
    t.call("Connect", &[])?;
    Ok(t)
}
fn folder() -> Result<Disp> {
    let t = service()?;
    t.obj("GetFolder", &[s(FOLDER)]).or_else(|_| t.obj("GetFolder", &[s(r"\")])?.obj("CreateFolder", &[s(FOLDER)]))
}
fn xml(text: &str) -> String {
    html_escape::encode_quoted_attribute(text).into_owned()
}

fn definition(trigger: &str, job: &str, id: &str, expire: bool) -> String {
    let after = if expire { "<DeleteExpiredTaskAfter>PT1H</DeleteExpiredTaskAfter>" } else { "" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers>{trigger}</Triggers>
<Principals><Principal id="Author"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><StartWhenAvailable>true</StartWhenAvailable><ExecutionTimeLimit>PT30M</ExecutionTimeLimit>{after}</Settings>
<Actions Context="Author"><Exec><Command>{}</Command><Arguments>{job} {id}</Arguments><WorkingDirectory>{}</WorkingDirectory></Exec></Actions>
</Task>"#,
        xml(&root().join(r"bin\hamzaw.exe").to_string_lossy()),
        xml(&root().to_string_lossy()),
    )
}

/// Have Windows run `hamzaw.exe JOB ID` for the current user, with no window.
pub fn register(name: &str, trigger: &str, job: &str, id: &str, expire: bool) -> Result<()> {
    const CREATE_OR_UPDATE: i32 = 6;
    const INTERACTIVE_TOKEN: i32 = 3;
    let args = [s(name), s(&definition(trigger, job, id, expire)), i(CREATE_OR_UPDATE), empty(), empty(), i(INTERACTIVE_TOKEN)];
    folder()?.call("RegisterTask", &args).context("Task Scheduler refused it")?;
    Ok(())
}
pub fn unregister(name: &str) -> Result<()> {
    folder()?.call("DeleteTask", &[s(name), i(0)])?;
    Ok(())
}
pub fn start(name: &str) -> Result<()> {
    folder()?.obj("GetTask", &[s(name)])?.call("Run", &[empty()])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn definitions_are_valid_xml() {
        let x = definition("<TimeTrigger/>", "notify", "ab12", true);
        let doc = roxmltree::Document::parse(&x).unwrap();
        let text = |n: &str| doc.descendants().find(|d| d.tag_name().name() == n).unwrap().text().unwrap().to_string();
        assert_eq!(text("Arguments"), "notify ab12");
        assert!(text("Command").ends_with(r"bin\hamzaw.exe"));
    }
}

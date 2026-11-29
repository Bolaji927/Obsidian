---
type: 1on1
date: {{date:YYYY-MM-DD}}
with:
tags: [1on1]
---
# 1-on-1 · Week of {{date:MMM D, YYYY}}

> [!tip]- How to add tasks
> Add tasks under the category they belong to, then tag them on the same line:
> - **Timeframe:** `[when:: now]` this week · `[when:: soon]` upcoming · `[when:: later]` long term (months out)
> - **Priority:** `[priority:: high]` · `[priority:: med]` · `[priority:: low]`
> - **Due date:** `[due:: 2026-12-15]`. Anything due in the next 7 days moves to **This week** on its own, and anything due within 8 weeks moves to **Upcoming**.
> - **Subtasks:** indent them under a bigger goal. A subtask with no timeframe of its own uses its goal's, so tag the parts you're doing now with `[when:: now]`.
>
> The board collects open tasks from **every** 1-on-1 note, so unfinished work carries forward. Tick boxes on the board or in any note.

## 🧭 My board

```dataviewjs
await dv.view("Templates/scripts/one-on-one-board", { mode: "horizon" })
```

## 🗣️ For the meeting

**🏆 Wins since last time**

```dataviewjs
await dv.view("Templates/scripts/one-on-one-board", { mode: "done", days: 7 })
```

**❓ Questions / decisions I need**
- 

**🚧 Blockers / support needed**
- 

## 📂 Work plan

### Program Systems & Process Mgt
- [ ] 

### Core Team/Volunteer development
- [ ] 

### Governance & Cmte Support
- [ ] 

### Partnership & Cmty Engagement
- [ ] 

### Homeowner Ed/DIY & Home TEC
- [ ] 

### Financial Stewardship & Funding Support
- [ ] 

### Leadership & Supervision
- [ ] 

### Other Admin
- [ ] 

## 📋 Report view (by category, in work-plan order)

```dataviewjs
await dv.view("Templates/scripts/one-on-one-board", { mode: "category" })
```

## 📝 Meeting notes
- 

## ➡️ Follow-ups from my boss
- [ ] 

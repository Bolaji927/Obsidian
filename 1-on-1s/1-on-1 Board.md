# 🧭 1-on-1 Board

Every open task from your weekly 1-on-1 notes in one place. New weekly notes go in this folder and use the **Weekly 1-on-1** template (`Templates/Weekly 1-on-1.md`).

```dataviewjs
await dv.view("Templates/scripts/one-on-one-board", { mode: "horizon" })
```

## 🏆 Done in the last 2 weeks

```dataviewjs
await dv.view("Templates/scripts/one-on-one-board", { mode: "done", days: 14 })
```

## 📋 By category

```dataviewjs
await dv.view("Templates/scripts/one-on-one-board", { mode: "category" })
```

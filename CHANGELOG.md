# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.1.1] - 2026-12-27

### Bug Fixes

- *(workspaces)* Normalize hyphenated and unhyphenated `user_uuid_id` and `owner_user_uuid_id` values in Plane migration and use hyphen-insensitive UUID matching across workspace, task, goal, reminder, role, and draft queries

## [1.1.0] - 2026-12-27

### Features

- *(downloads)* Add unified 4-platform FSM and GitHub Releases download proxy ([`1dd22cc`](https://github.com/wilsonborba/tasks_api/commit/1dd22cc983f4a8c8b0dab128fc4251c68271c1c0))

### Other Changes

- Merge pull request #28 from wilsonborba/feature/27-proxied-app-downloads

feat(downloads): add unified 4-platform FSM and GitHub Releases download proxy ([`efdd278`](https://github.com/wilsonborba/tasks_api/commit/efdd27827f60845feab8bdf2451554820007c029))

### Miscellaneous Tasks

- *(gitflow)* Back-merge v1.0.0 into feature/main ([`737f1af`](https://github.com/wilsonborba/tasks_api/commit/737f1afdd058a68f1c030c4b6e651f12996bd7d0))
## [1.0.0] - 2026-12-26

### Features

- *(core)* Bootstrap Rust DDD skeleton, logging, and operational endpoints ([`ebdf2b0`](https://github.com/wilsonborba/tasks_api/commit/ebdf2b035c28745479a353513e642264f3281b7f))
- *(auth)* Implement gateway x-uuid context, app keys, and cross-app policy ([`b1e554b`](https://github.com/wilsonborba/tasks_api/commit/b1e554b9be1abf01dfcf2bdea15403fe90c7cadd))
- *(storage)* Add migrations, versioned schema guardrail, store adapters, and ops scripts ([`9d65c6d`](https://github.com/wilsonborba/tasks_api/commit/9d65c6dfdc3eb4b1e8072e15710a7ef46a879330))
- *(workspaces)* Implement workspaces, RBAC members, invite links, and list groups ([`66ce782`](https://github.com/wilsonborba/tasks_api/commit/66ce782411bef761316e8e97d6e2bc5aaffdaf9f))
- *(tasks)* Implement simple To Do CRUD, subtasks, smart views, cache, and attachments ([`67f8e1b`](https://github.com/wilsonborba/tasks_api/commit/67f8e1b4a18304ae8b73503657ed3b794e9fecf9))
- *(schedules)* Implement flexible schedules, horizons, and reminders dispatcher ([`12d7b79`](https://github.com/wilsonborba/tasks_api/commit/12d7b79063ed75118354024084fdde423569b457))
- *(planning)* Add private focus roles and separate optional goals ([`9626298`](https://github.com/wilsonborba/tasks_api/commit/962629867cfa5e8803edc1f4a93a2b452a73ff46))
- *(public)* Add explicit public task sharing with strict allowlist ([`96f7ab5`](https://github.com/wilsonborba/tasks_api/commit/96f7ab58fe14cd549e6f716a35ff0d43bea15e16))
- *(drafts)* Add synchronized ai_task_drafts API and expiry worker ([`d9b4e28`](https://github.com/wilsonborba/tasks_api/commit/d9b4e28f0d44e6b1d8571b659affa02dbfc4e697))
- *(structured)* Add projects, sections, flags, tags, promotion, and custom schemas ([`613c95b`](https://github.com/wilsonborba/tasks_api/commit/613c95b1f6f2ec3559be1b2397e29a3d5e503834))
- *(collaboration)* Implement workspace agents, assignees, dependencies, comments, activity log, and external links ([`6993592`](https://github.com/wilsonborba/tasks_api/commit/6993592364c40b09f0f9cfebcc79824c60942558))
- *(planning-pro)* Implement cycles, milestones, saved views, events, and signed webhooks ([`ed1aaf2`](https://github.com/wilsonborba/tasks_api/commit/ed1aaf2f2dd809434774040bccc80a7ed69faf4b))

### Bug Fixes

- *(auth)* Enforce app-team isolation, member write roles, and non-optional owner_app_id ([`f999910`](https://github.com/wilsonborba/tasks_api/commit/f999910fc8f95dd880e81b63f46170dab9ed6259))
- *(workspaces)* Redact invite tokens in logs and enforce cross-app invite isolation ([`6e764aa`](https://github.com/wilsonborba/tasks_api/commit/6e764aa0a84e8f30f056690b67fbb09fb364f037))
- *(structured)* Preserve existing custom_fields across todo edits after demotion ([`f0b5354`](https://github.com/wilsonborba/tasks_api/commit/f0b5354f06ab29156e38c9e0f3202b7caa7871d6))

### Other Changes

- Merge pull request #14 from wilsonborba/feature/1-core-skeleton

feat(core): bootstrap Rust DDD skeleton, logging, and operational endpoints ([`658c380`](https://github.com/wilsonborba/tasks_api/commit/658c3808efce4dce4545371eb1fc5e5ce91615ca))
- Merge pull request #15 from wilsonborba/feature/2-auth-actor-context

feat(auth): implement gateway x-uuid context, app keys, and cross-app policy ([`e141865`](https://github.com/wilsonborba/tasks_api/commit/e1418651a9e6a7cec0161064486082b9cbb3a014))
- Merge pull request #16 from wilsonborba/feature/3-storage-guardrail-adapters

feat(storage): add migrations, versioned schema guardrail, store adapters, and ops scripts ([`830e0ca`](https://github.com/wilsonborba/tasks_api/commit/830e0ca2e8b3df732619d2fd630eeb9912a3e010))
- Merge pull request #17 from wilsonborba/feature/4-workspaces-rbac-invites-lists

feat(workspaces): implement workspaces, RBAC members, invite links, and list groups ([`6c7e77d`](https://github.com/wilsonborba/tasks_api/commit/6c7e77d3d5303b5cfaf1272a54a253fc3d0a2a89))
- Merge pull request #18 from wilsonborba/feature/5-simple-todo-crud-cache-fsm

feat(tasks): implement simple To Do CRUD, subtasks, smart views, cache, and attachments ([`6c9acc7`](https://github.com/wilsonborba/tasks_api/commit/6c9acc79aa7576b1c0352661e5bb988867f8b62c))
- Merge pull request #19 from wilsonborba/feature/6-schedules-horizons-reminders

feat(schedules): implement flexible schedules, horizons, and reminders dispatcher ([`a1c971b`](https://github.com/wilsonborba/tasks_api/commit/a1c971bad08a2cd608e1eb28ed0712f0ac518e5c))
- Merge pull request #20 from wilsonborba/feature/7-roles-and-goals

feat(planning): implement private focus roles and separate optional goals ([`0eae6d3`](https://github.com/wilsonborba/tasks_api/commit/0eae6d36b049c846052e9e4468f834c6360fb06d))
- Merge pull request #21 from wilsonborba/feature/8-public-task-sharing

feat(public): implement explicit public task sharing with strict allowlist ([`82ff531`](https://github.com/wilsonborba/tasks_api/commit/82ff5315f89a5a03c87a8fab55a51ed2f1000e0e))
- Merge pull request #22 from wilsonborba/feature/9-ai-task-drafts

feat(drafts): implement synchronized ai_task_drafts API and expiry worker ([`39a71d1`](https://github.com/wilsonborba/tasks_api/commit/39a71d1d967c4ce8dd80e70d44b11e8d5e6e7d0d))
- Merge pull request #23 from wilsonborba/feature/10-plane-slim-migration

chore(migration): add Plane Slim read-only export, import CLI, and runbook ([`1a95425`](https://github.com/wilsonborba/tasks_api/commit/1a9542551ee842437581f37446e0a0b446d80e49))
- Merge pull request #24 from wilsonborba/feature/11-structured-projects-flags-schemas

feat(structured): implement Projects, Sections, flags, tags, promotion, and custom schemas ([`3ca4ab6`](https://github.com/wilsonborba/tasks_api/commit/3ca4ab658a94b8d95914d9f2981f4c09e0c19c32))
- Merge pull request #25 from wilsonborba/feature/12-collaboration-and-workspace-agents

feat(collaboration): add workspace agents, assignees, dependencies, comments, activity log, and external links ([`f301909`](https://github.com/wilsonborba/tasks_api/commit/f301909caed3babd14f86ad85b90177fa2dd8a8c))
- Merge pull request #26 from wilsonborba/feature/13-cycles-milestones-views-events

feat(planning-pro): implement cycles, milestones, saved views, events, and signed webhooks ([`07d9e55`](https://github.com/wilsonborba/tasks_api/commit/07d9e55bdeeaa41fa6836bd1a4f8edcbb5806f58))

### Miscellaneous Tasks

- *(repo)* Initialize tasks_api repository with Apache-2.0 and GitFlow baseline ([`4098d96`](https://github.com/wilsonborba/tasks_api/commit/4098d9629e88b61dea469f33c2f5c4f30ad770f4))
- *(migration)* Add Plane Slim read-only export, import CLI, and runbook ([`82998e7`](https://github.com/wilsonborba/tasks_api/commit/82998e7e65889cb9f466dedfb90d878c18ce0330))
- *(gitflow)* Promote feature/main to development for v1.0.0 ([`0315e6a`](https://github.com/wilsonborba/tasks_api/commit/0315e6a76295aef0ee145d12c98b10ffd43a73b1))
- *(release)* Prepare v1.0.0 ([`57cc0f0`](https://github.com/wilsonborba/tasks_api/commit/57cc0f0c970e3a5edb2b77c4e985c8d43221b7ea))
- *(release)* Publish v1.0.0 ([`b8fe7bc`](https://github.com/wilsonborba/tasks_api/commit/b8fe7bc7961119ed4a28870b27353d95ebf23229))
<!-- generated by git-cliff -->

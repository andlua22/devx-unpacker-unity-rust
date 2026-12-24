export const meta = {
  name: 'port-feature',
  description: 'Port one ledger feature: Sonnet writes it, a second agent reviews it against the original',
  phases: [
    { title: 'Port', detail: 'follow the port-feature skill' },
    { title: 'Review', detail: 'check the port against ARM64, data and cfg' },
    { title: 'Fix', detail: 'correct what the review confirmed' },
  ],
}

const id = typeof args === 'string' ? args : args && args.id
if (!id || !/^[A-Za-z0-9._-]+$/.test(id)) throw new Error('pass args {id: "<ledger id>"}')

const SKILL = 'Read .claude/skills/port-feature/SKILL.md and follow it.'

const REPORT = {
  type: 'object',
  properties: {
    ported: { type: 'array', items: { type: 'string' } },
    left_todo: { type: 'array', items: { type: 'string' } },
    verify_ok: { type: 'boolean' },
    needs_review: { type: 'boolean' },
    notes: { type: 'string' },
  },
  required: ['ported', 'left_todo', 'verify_ok', 'needs_review', 'notes'],
}

const VERDICT = {
  type: 'object',
  properties: {
    problems: {
      type: 'array',
      items: {
        type: 'object',
        properties: {
          where: { type: 'string' },
          claim: { type: 'string' },
          evidence: { type: 'string' },
        },
        required: ['where', 'claim', 'evidence'],
      },
    },
    summary: { type: 'string' },
  },
  required: ['problems', 'summary'],
}

function review(report, round) {
  return agent(
    [
      'Review the port of the ledger feature', id, 'in bevy_zero_game/src/ported/. Do not edit any file.',
      SKILL,
      'Try to show the port is wrong. For every ported method, read the original in the disassembly or cfg data yourself and compare. Check that each source tag is true, that not_applicable notes are justified, that nothing was guessed without being marked, that the tests would fail if the behaviour broke, and that no pseudo-C was copied into a tracked file.',
      'Run port verify and look at the screenshots. Report only problems you confirmed, each with its evidence.',
      'What the author reported:', JSON.stringify(report),
    ].join(' '),
    { label: ['review', id, round].join(':'), phase: 'Review', schema: VERDICT },
  )
}

phase('Port')
let report = await agent(
  ['Port the ledger feature', id, 'of this repository.', SKILL, 'Report what you ported, what is left and what you could not determine.'].join(' '),
  { label: ['port', id].join(':'), phase: 'Port', model: 'sonnet', schema: REPORT },
)
if (!report) return { id, error: 'the porting agent did not finish' }

let verdict = await review(report, 1)
if (verdict && verdict.problems.length) {
  log([verdict.problems.length, 'problems confirmed; fixing'].join(' '))
  report = await agent(
    [
      'A reviewer found problems in the port of the ledger feature', id, '. Check each against the original, fix the ones that hold, and say which you rejected and why.',
      SKILL,
      'Problems:', JSON.stringify(verdict.problems),
    ].join(' '),
    { label: ['fix', id].join(':'), phase: 'Fix', model: 'sonnet', schema: REPORT },
  )
  verdict = report ? await review(report, 2) : verdict
}

return { id, report, open_problems: verdict ? verdict.problems : null, review: verdict ? verdict.summary : 'no review' }

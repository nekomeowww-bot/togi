import assert from 'node:assert'
import path from 'node:path'

import * as vscode from 'vscode'

// Compiled to CommonJS (.cts): the extension test host only installs
// the mocha globals for CJS loads. __dirname is dist-e2e/ at runtime.
const fixtureUri = (): vscode.Uri =>
  vscode.Uri.file(path.resolve(__dirname, '..', 'e2e', 'fixture', 'main.tg'))

const sleep = async (ms: number): Promise<void> => {
  await new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms)
    void timer
  })
}

const waitForDiagnostics = async (uri: vscode.Uri): Promise<readonly vscode.Diagnostic[]> => {
  const deadline = Date.now() + 30_000
  let diagnostics = vscode.languages.getDiagnostics(uri)
  while (
    !diagnostics.some(diagnostic => diagnostic.code === 'togi/habit-let-keyword')
    && Date.now() < deadline
  ) {
    await sleep(250)
    diagnostics = vscode.languages.getDiagnostics(uri)
  }
  return diagnostics
}

describe('togi extension', () => {
  it('publishes diagnostics and offers the const quick fix', async () => {
    const uri = fixtureUri()
    const document = await vscode.workspace.openTextDocument(uri)
    await vscode.window.showTextDocument(document)

    const diagnostics = await waitForDiagnostics(uri)
    assert.ok(
      diagnostics.some(diagnostic => diagnostic.code === 'togi/habit-let-keyword'),
      `expected the habit diagnostic, got: ${JSON.stringify(diagnostics)}`,
    )

    const actions = await vscode.commands.executeCommand<readonly vscode.CodeAction[]>(
      'vscode.executeCodeActionProvider',
      uri,
      new vscode.Range(0, 0, 0, 5),
    )
    assert.ok(
      actions?.some(action => action.title.includes('replace `const`')),
      `expected the const quick fix, got: ${JSON.stringify(actions)}`,
    )
  })
})

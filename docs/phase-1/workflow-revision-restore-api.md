# API de restauração de revisão

`POST /api/workflows/{id}/draft/restore` exige uma sessão ativa de
operador e os quatro campos abaixo. Use `null` em `expected_generation`
quando o workflow ainda estiver sem rascunho.

```json
{
  "request_key": "restore-example",
  "source_revision": 1,
  "expected_revision": 2,
  "expected_generation": null
}
```

A resposta `200` contém `generation`, `source_revision` e
`base_revision`. O mesmo operador pode repetir a chave e os seletores
para recuperar o mesmo recibo após perder a resposta ou reiniciar o
servidor. Nesse caso, a geração do recibo pode ser anterior à geração
atual. Consulte o rascunho antes de substituir conteúdo local no editor.

A rota reutiliza o limite HTTP de corpo, a revalidação da sessão e as
precondições do store SQLite. Retorna `401` para sessão ausente ou
revogada, `403` para perfil sem escopo ou publicação protegida por MCP,
`404` para origem inexistente e `409` para chave reutilizada com outros
seletores ou confirmação obsoleta. O histórico, a revisão ativa e o
vínculo dos runs permanecem disponíveis durante a restauração.

O teste em loopback usa workflows sintéticos para exercitar códigos
HTTP, a troca da geração, preservação de runs, revogação de sessão e
recuperação do recibo após reinício. A verificação HTTP para a fixture
MCP requer que o preflight local disponibilize esse recurso. Os testes
Rust do store cobrem a política para origem e publicação ativa.

[Evidência](evidence/workflow-revision-restore-api.json) ·
[Checkpoint](../rades/workflow-revision-restore-api-state.json)

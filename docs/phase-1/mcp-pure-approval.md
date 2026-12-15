# F1-MCP-PURE-APPROVAL · Recibo de chamada pura

A API local permite a um operador autenticado aprovar uma execução da fixture
`fixture.text_preview`. Um recibo registra o operador, a ferramenta, o
SHA-256 do esquema e o SHA-256 dos argumentos validados, além das datas de
aprovação, expiração e consumo. O banco guarda o digest dos argumentos.
O texto e o resultado da chamada são usados em memória para devolver a
resposta ao operador.

Para habilitar a API, configure a autenticação local e
`REDDINGTON_MCP_PREVIEW_ROOT` com o caminho absoluto de um checkout confiável
que contém a integração do Reddington. O servidor invoca o módulo fornecido
nesse checkout com interpretador e argumentos fixos. A requisição HTTP
fornece somente os argumentos validados da fixture. O peer fica isolado em
Bubblewrap pelo módulo Python, que mantém o protocolo e o esquema fixados.

| Operação | Contrato |
|---|---|
| `POST /api/mcp/pure/approvals` | Aprovação explícita com `tool`, `schema_sha256` e `arguments`. Retorna o recibo em HTTP 201. |
| `GET /api/mcp/pure/approvals/{id}` | Consulta o recibo pelo mesmo operador e login. O identificador interno do login não é devolvido. |
| `POST /api/mcp/pure/approvals/{id}/invoke` | Recebe o objeto de argumentos e consome o recibo antes de iniciar a fixture. Retorna o recibo e o resultado estruturado. |

O hash dos argumentos usa o JSON compacto do objeto validado, serializado
com `text` e `limit` nessa ordem e codificado em UTF-8. Mudar a ordem de
chaves na requisição preserva a aprovação. Mudar um valor exige outra
aprovação. Cada recibo expira em dois minutos e pertence ao login que o
emitiu. Logout, nova sessão ou reinício do servidor removem esse vínculo.
Contas de perfil e o modo legado sem autenticação ficam fora desse fluxo.

Uma transação SQLite imediata valida o recibo e grava o consumo antes do
despacho. A segunda conexão concorrente encontra o recibo consumido.
Se o peer falhar após o consumo, o resultado fica `failed` e o recibo
permanece consumido. Uma interrupção antes de registrar o resultado deixa
o consumo registrado e o resultado em aberto. A mesma aprovação não
autoriza outro despacho. O checkout de execução também verifica o tipo
da saída e se ela corresponde à transformação pura esperada.

O servidor admite uma chamada simultânea por processo e limita aprovações
ativas a 32 por banco. O prazo da fixture continua em cinco segundos.
O processo servidor aplica um prazo externo de sete segundos e limita a
saída do adaptador a 8 KiB. O escopo é a fixture pura local. O próximo
lote é apresentar a revisão e a aprovação no Studio.

## Validação

```sh
cargo build --locked
python3 tests/mcp_approval_smoke.py
python3 tests/mcp_approval_smoke.py --sandbox
```

A suíte verifica vínculo de argumentos, esquema e login; expiração;
perfil sem acesso; ordem de chaves equivalente; consumo único em duas
conexões SQLite; terminal após falha; migração e compatibilidade do backup.
O ensaio em Bubblewrap retornou `áβ💡` e `truncated: true` por uma aprovação
HTTP e recusou reutilizar seu recibo. O smoke padrão da CI usa um adaptador
controlado para também verificar a transição de falha sem dependência de
namespaces no runner.

[Identidade local](identity.md) · [Contrato da chamada pura](mcp-pure-call.md) ·
[Smoke de aprovação](../../tests/mcp_approval_smoke.py)

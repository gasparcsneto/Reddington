# F1-MCP-WORKFLOW-DISPATCH · Execução autenticada da fixture

A API local publica, admite e repete workflows v2 quando a capacidade
MCP está habilitada. A operação exige o perfil de operador autenticado,
`REDDINGTON_MCP_WORKFLOW=1`, Linux, Python em `/usr/bin/python3` e
Bubblewrap com namespaces funcionais. A inicialização prova o isolamento
com um comando inerte. Se a prova falhar, a capacidade fica indisponível e
publicação, admissão e despacho v2 são recusados. Um servidor que abre
dados v2 continua exigindo identidade mesmo com a capacidade desabilitada.
O modo padrão da interface é v1. Opere um servidor HTTP por banco e
atualize os workers conforme as instruções da migração SQLite 7.
[Store e migração](mcp-workflow-store.md)

## Fluxo de API

| Operação | Rota e efeito |
|---|---|
| Consultar capacidade | `GET /api/mcp/workflow` retorna protocolo, ferramenta, hash do esquema e hash do pacote disponíveis, ou `null`. |
| Publicar e executar | `POST /api/workflows` aceita o documento v2. `POST /api/runs` admite a revisão. Um worker comum confirma o predecessor. |
| Revisar | Consulte o run e sua revisão fixada para ler os argumentos. `GET /api/runs/{id}/steps/{node}/mcp-approval` informa o hash da proposta, a geração e o prazo de espera. |
| Aprovar | `POST` na mesma rota recebe `proposal_sha256` e `expected_generation`. A atualização devolve a geração do recibo. |
| Despachar | `POST /api/runs/{id}/steps/{node}/mcp-dispatch` recebe `generation`. O supervisor reserva e conclui o passo. Consulte o run ou os eventos para acompanhar o resultado. |
| Cancelar ou repetir | As rotas de cancelamento e replay preservam a semântica do store. Replay cria nova proposta e exige nova aprovação. |

A revisão, a aprovação e o despacho são ações distintas do operador.
A aprovação pendente pode ser substituída mediante a geração atual.
A sessão revogada, o recibo de outro login, a geração antiga e a entrada
fora da capacidade aprovada impedem a reserva.

O supervisor adquire a barreira de sessão antes da transação SQLite
especializada e confirma a sessão e o prazo após adquirir a reserva de
escrita. Login substituído e logout usam a mesma barreira. O consumo
da aprovação e o evento de reserva antecedem o subprocesso. A conexão
HTTP pode encerrar após a reserva. A tarefa supervisionada mantém a
responsabilidade pelo checkpoint. O limite de um despacho simultâneo é
por supervisor. A validação de epoch e lease no SQLite vale para todas
as conexões.

A execução confere a lease antes do spawn e durante a espera. O
cancelamento fecha a lease no SQLite e retira a execução do supervisor.
O adaptador usa encerramento ao perder seu supervisor e o Bubblewrap
encerra o peer ao perder o pai. Uma saída atrasada tem o commit recusado.
O prazo externo é o menor entre sete segundos e a lease restante. O
protocolo da fixture tem prazo de cinco segundos e a saída do adaptador
é limitada a 8 KiB. A perda de processo após consumo conserva o
resultado incerto terminal da reserva durável.

## Proveniência e limites

O binário inclui os seis arquivos da fixture documentada. Ele calcula
o hash do pacote e compara com o valor revisto antes de oferecer a
capacidade. Os arquivos copiados para um diretório privado de execução
têm modo `0400`. O peer recebe arquivos verificados em leitura via
Bubblewrap, sem egress nem acesso a diretórios arbitrários. Python,
Bubblewrap, o binário e a conta do serviço integram a base de confiança.
A integração existente de preview avulso pode usar outra raiz configurada.
A execução de workflow usa exclusivamente o pacote embutido.
[Formato, hash e Semântica](mcp-workflow-spec.md)

| Ensaio | Evidência |
|---|---|
| Execução real | `python3 tests/mcp_workflow_smoke.py --require-sandbox` executou o preview Unicode e confirmou a saída, a trilha de reserva e o replay no Cloud. |
| Indisponibilidade de sandbox | O mesmo teste executou em namespace temporário com o lançador substituído por um comando que falha. A publicação v2 e o despacho foram recusados. A CI usa o ramo que a infraestrutura oferece. |
| Autorização e proveniência | O teste HTTP rejeitou perfil, sessão revogada, geração anterior e digest incorreto. O preview real usou os bytes embutidos mesmo com a raiz avulsa apontando para um módulo inválido. |
| Cancelamento e concorrência | O teste HTTP cancelou antes da reserva. O ensaio Rust reteve a execução com uma fixture controlada, confirmou exclusão de nova execução enquanto a vaga estava ocupada e verificou cancelamento após a reserva sem gravar saída. |
| Revogação e arquivos privados | Ensaios Rust cobriram os acessos capturados antes do logout ou da troca de login, os modos dos arquivos e o hash do pacote. |

Os ensaios após a reserva usam execução controlada no teste Rust.
A latência de encerramento do processo real e o consumo de tokens
ficaram sem medição neste lote.
[Teste HTTP](../../tests/mcp_workflow_smoke.py) ·
[Testes do supervisor](../../src/mcp_workflow.rs)

## Retomada

`F1-STUDIO-MCP-WORKFLOW` integra publicação v2, revisão do passo fixado,
aprovação, despacho e inspeção de eventos ao Studio. A aceitação
inclui desktop, viewport de smartphone, navegação por teclado e a
negação de ações sem a capacidade ou o login correspondente.

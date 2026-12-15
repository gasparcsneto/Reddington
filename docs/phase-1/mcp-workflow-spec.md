# F1-MCP-WORKFLOW-SPEC · Aprovação de um nó MCP puro

Esta especificação descreve o contrato do próximo lote. O runtime em
produção continua aceitando o documento v1 e oferece a fixture MCP fora
dos workflows. O modelo de aceitação desta entrega exercita a decisão
proposta sem executar peers, mutar o banco de produção ou habilitar nós.

## Documento e capacidade

O recorte inicial usa um documento `schema_version: 2` com uma raiz
`manual`, operações `set` existentes e um único nó `mcp_pure` que possui
exatamente um predecessor. IDs, fan-out, grafo acíclico e limites de v1
permanecem válidos. O nó declara um objeto `mcp` com `tool`, `protocol`,
`schema_sha256`, `fixture_sha256` e `arguments`. Seu único tool no recorte é
`fixture.text_preview`, via MCP stdio `2025-11-25`. Os argumentos literais
são `{text, limit}` e seguem os limites do contrato da fixture. O JSON
compacto UTF-8 desse objeto tipado, na ordem `text`, `limit`, produz seu
SHA-256. O predecessor serve de dependência. A saída desse nó é
`{preview, truncated}`; filhos recebem esse objeto no contrato habitual.

A publicação de v2 exige operador autenticado e revisão com o pacote,
esquema e argumentos validados. A admissão de v2 exige que o supervisor
local autenticado tenha a capacidade habilitada e o mesmo pacote disponível.
Um banco que contém dados v2 exige autenticação na inicialização do servidor,
mesmo com a execução MCP desabilitada, para preservar a autorização das
leituras. Um banco apenas com v1 conserva o modo local legado.
O fluxo de v1 e seus workers comuns continuam usando as operações
anteriores. A implementação deve materializar a distinção de executores
na seleção dos passos: somente o supervisor autenticado pode reservar
um nó `mcp_pure`. Um subprocesso de worker comum pode concluir `manual`
e `set` no mesmo run, inclusive o predecessor do nó em aprovação. Para
migrar o banco, pare versões antigas do servidor e dos workers antes de
iniciar processos da versão compatível. Backups v1 e runs já persistidos
precisam ser validados no teste de migração.

O SHA-256 do pacote da fixture usa o prefixo UTF-8
`reddington:mcp-fixture:v1\n` seguido das linhas
`caminho_relativo\tsha256_do_arquivo\n`, ordenadas pelo caminho ASCII.
Os arquivos são `integrations/__init__.py`, `integrations/mcp.py`,
`integrations/mcp_pure.py`, `integrations/mcp_pure_contract.py`,
`integrations/mcp_pure_peer.py` e `integrations/stdio.py`. O dispatcher
precisa executar uma cópia privada e imutável dos bytes verificados,
disponibilizada pela implantação confiável e montada em leitura no
sandbox. O digest vincula o código do pacote. Interpretador, Bubblewrap
e sistema operacional fazem parte da base de execução confiável e têm
proveniência à parte. Um checkout alterado no lugar não pode substituir a
cópia aprovada. Nenhum campo do documento fornece comandos, mounts,
credenciais ou endpoints de rede.

[Documento de exemplo v2](../../tests/fixtures/workflow-mcp-v2.json) ·
[Contrato v1](core-spec.md) · [Contrato da fixture](mcp-pure-call.md)

## Vínculo e aprovação

A admissão grava a revisão e entrada no mesmo commit que cria os passos.
A transação de conclusão do predecessor coloca o nó MCP em
`awaiting_approval`, fixa a proposta e adiciona `step.approval_required`.
O run continua `running` e ocupa uma vaga de admissão. O passo aguarda sem
lease e sem consumir tentativa. A espera total tem limite de dez minutos
contados a partir desse commit. Aprovações sucessivas preservam o prazo da
espera original.

O vínculo da proposta usa os campos abaixo, na ordem apresentada, em
JSON compacto UTF-8. Seu SHA-256 inclui o prefixo
`reddington:mcp-workflow-approval:v1\n`. Números são inteiros do domínio,
e digests são hexadecimais minúsculos de 64 caracteres.

| Campos | Fonte de autoridade |
|---|---|
| `workflow_id`, `revision`, `run_id`, `node_id` | Run e revisão imutável carregados pelo servidor |
| `tool`, `protocol`, `schema_sha256`, `arguments_sha256`, `fixture_sha256` | Nó validado e digest calculado pelo servidor |

O operador autenticado lê a proposta e os argumentos literais da revisão.
Uma operação de aprovação separada, candidata a
`POST /api/runs/{id}/steps/{node}/mcp-approval`, recebe o
`proposal_sha256` revisado e a `expected_generation` observada. O
servidor recalcula o vínculo. A resposta identifica o operador, o recibo,
a geração e o prazo. Sessões de perfil e o modo legado não podem aprovar.
Dados de entrada, agentes e definições de workflow não podem emitir,
anexar ou reusar recibos.

A criação do recibo, a substituição de um recibo anterior ainda não
consumido e a atualização de `expected_generation` são uma única
transação. A primeira geração esperada é zero. Uma revisão humana pode
substituir uma aprovação pendente informando a geração atual. Duas
aprovações com a mesma geração produzem um vencedor e um conflito.
Aprovação consumida e passos terminais não aceitam substituição. O recibo
expira no menor valor entre 120 segundos depois da aprovação e o limite
original da espera. Vencido um recibo sem consumo, o passo volta a aguardar
aprovação enquanto houver tempo. O usuário pode recusar o disparo deixando
a proposta sem aprovar ou cancelando o run pela operação existente.

O recibo guarda identificador de aprovador, escopo opaco do login e um
identificador aleatório da instância autenticada que o emitiu. Não
persiste bearer. Somente essa instância pode consumir o recibo, enquanto
o login segue válido. Outra instância pode exibir o estado do run e um
operador pode explicitamente substituir um recibo pendente por uma
aprovação nova. Reiniciar a instância perde a autoridade sobre o recibo
anterior, inclusive quando o banco é restaurado de um backup que o
continha sem consumo. Não há reconciliação que renove automaticamente um
login ou reconstitua uma autorização.

Os eventos registram IDs, geração, ator, referências de aprovação e
códigos de estado. Não incluem o texto, a saída bruta do peer ou os
identificadores internos do login. Os argumentos literais permanecem
na revisão e o resultado confirmado permanece no checkpoint, ambos
protegidos pelas rotas de operador. A trilha do run continua ordenada
pela sequência do banco.

## Reserva e recuperação

| Transição | Unidade atômica |
|---|---|
| Predecessor confirmado | Checkpoint, proposta e evento; nó MCP aguarda aprovação |
| Aprovação ativa | Recibo vinculado, geração atual e evento de aprovação; nó apto a uma reserva |
| Reserva antes do spawn | Confirma run aberto, proposta, capacidade, prazo, login vivo, emissor e geração. Consome o recibo, associa worker e epoch ao passo e grava `step.mcp_reserved` |
| Resultado confirmado | Confirma epoch, autor da reserva, estado e prazo. Grava saída validada, libera filhos e adiciona eventos juntos |
| Recusa ou prazo após reserva | Grava falha terminal com código redigido. Preserva o recibo consumido |
| Cancelamento | Revoga aprovação pendente, fecha o run e bloqueia novos claims ou commits atrasados |

A revogação do login e a reserva compartilham uma barreira local ao
supervisor emissor. A ordem de aquisição é barreira de sessão e depois
transação SQLite. Uma revogação que vencer a barreira impede a reserva.
Depois que a reserva confirma, a revogação não desfaz a admissão. Cancelar
nesse ponto impede o commit atrasado e solicita encerramento cooperativo do
peer. O cancelamento anterior à reserva assegura ausência de despacho;
depois dela, o processo pode já ter sido iniciado.

A reserva exige que o relógio de autoridade esteja no intervalo
`[approved_ms, expires_ms)` e usa uma lease fixa de dez segundos. O
supervisor confere estado e prazo antes do spawn. O limite externo de
execução é o menor entre sete segundos e o tempo restante da lease. O limite do
protocolo é de cinco segundos e a saída do adaptador fica limitada a 8 KiB.
O supervisor mantém uma chamada da fixture em andamento. A espera por
aprovação não ocupa essa vaga. Se o processo cair entre a reserva e a
confirmação, o vencimento da lease encerra o passo com
`mcp_outcome_unknown`, mesmo se o peer não tiver chegado a iniciar.
Nenhum scanner recoloca esse passo em `ready`. Uma chamada cuja falha era
conhecida pelo executor termina com código de falha ou timeout redigido.
Uma resposta atrasada tem o commit recusado pelo estado, epoch ou prazo.
O limite total de espera sem aprovação termina em
`mcp_approval_wait_expired`. O fluxo integra a fila de dead letter existente
e não libera filhos de passos falhos ou cancelados.

Repetir a submissão com a mesma chave idempotente e entrada reutiliza o
mesmo run e preserva a geração ativa. Replay explícito de um run terminal
cria outro run com a revisão e entrada fixadas do original. A nova
identidade de run impede a reutilização da aprovação. Um backup restaurado
num processo novo não tem o login vivo do recibo original. A garantia é
uma única **reserva durável** por passo de run. A janela entre a transação
e o subprocesso continua sujeita a resultado incerto. [Durabilidade](durability.md)

## Critérios de aceitação da implementação

| ID | Ensaio determinístico | Resultado exigido no runtime |
|---|---|---|
| MWF-01 | Publicar exemplo v2, alterar campos do vínculo e reiniciar com autenticação desligada | V2 exige capacidade e operador para execução. Cada alteração no vínculo exige revisão nova. Um banco com v2 exige autenticação. V1 preserva publicação, execução e exportação. |
| MWF-02 | Predecessor conclui enquanto dois operadores aprovam a mesma geração | Uma proposta aparece após o checkpoint. Duas aprovações produzem um único recibo ativo. |
| MWF-03 | Duas conexões disputam a reserva e um worker comum tenta reivindicar o nó | Somente o supervisor emissor reserva e consome. O evento de reserva e o consumo confirmam juntos. |
| MWF-04 | Revogar login, trocar instância ou mudar de pacote antes de reservar | A aprovação não despacha. Um operador pode aprovar novamente dentro do prazo; a capacidade indisponível bloqueia a reserva. |
| MWF-05 | Relógio atinge o prazo do recibo e depois o prazo total da espera | Recibo expirado não habilita chamada. O prazo total encerra o run sem consumo. |
| MWF-06 | Cancelar antes da reserva e depois da reserva | No primeiro caso não há despacho. No segundo, o recibo continua consumido e a saída tardia não é gravada. |
| MWF-07 | Interromper após reserva e antes do spawn, durante o processo e antes do commit de saída | A lease expira em resultado incerto terminal. Nenhuma nova chamada usa o recibo. |
| MWF-08 | Confirmar resultado válido e entregar confirmação atrasada de epoch anterior | Apenas a reserva vigente grava saída e libera um filho. Leitura por cursor preserva a ordem dos eventos. |
| MWF-09 | Repetir submissão, fazer replay e restaurar backup em nova instância | Idempotência preserva o run. Replay cria nova aprovação. A restauração não reativa o login antigo. |
| MWF-10 | Tentar executar texto que contém instruções e provocar erro com um valor sentinela | A fixture trata texto como dado. Logs e eventos mantêm metadados sanitizados; nenhum conteúdo do peer amplia capacidades. |

A suíte atual valida o modelo de referência de identidade, geração,
prazos, cancelamento e recuperação. Os casos de integração SQLite,
isolamento, migração e Studio passam pelo runtime quando o nó for
implementado. [Modelo e testes](../../tests/test_mcp_workflow_spec.py) ·
[Modelo de ameaças](../../audit/security/threat-model.md) ·
[ADR 0006](../decisions/0006-workflow-mcp-approval.md)

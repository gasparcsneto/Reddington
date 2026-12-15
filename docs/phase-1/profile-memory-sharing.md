# Compartilhamento autorizado de memória

**Estado** · Proposta C45 sobre `deb9daf922f89d3cae3412bf0f9216db66749297`.
O produto desse SHA limita leitura e busca de memória ao perfil autorizado.
Os turnos resolvem `recall_key` no próprio perfil. A configuração de login
aceita mais de um principal vinculado ao mesmo perfil. A nova autorização
precisa identificar o destinatário dentro desse perfil.
[Identidade](../../src/identity.rs) · [Busca atual](profile-memory-text-search-api.md) ·
[Admissão de turnos](../../src/model_turns.rs)

## Escopo e autorização

O dono concede acesso de forma explícita a uma revisão vigente de uma nota.
O dono é um principal autenticado com papel de perfil no perfil de origem.
O destinatário é um principal específico, vinculado a outro perfil da mesma
instalação. O destinatário precisa de sessão ativa no momento da leitura ou
da admissão. Operações de operador e de modo legado continuam no contrato
existente. A emissão, leitura como destinatário e revogação por dono da
concessão exigem o papel de perfil. Um membro vigente do perfil de origem
pode revogar uma concessão desse perfil.

O vínculo inclui `principal_id`, `profile_id` e um identificador estável da
filiação. A proposta acrescenta esse último identificador à configuração
local para contas que participam de compartilhamento. Uma rotação de token
com a mesma filiação pode manter as concessões. Remover uma filiação,
mudar de perfil ou atribuir a conta a outra pessoa invalida o vínculo e
exige um novo identificador. Em cada uso, o servidor confere a filiação
atual tanto do emissor quanto do destinatário. Assim, outro usuário do
perfil destinatário recebe a mesma resposta de uma referência ausente.

| Permissão explícita | Operação admitida |
| --- | --- |
| `read` | Descobrir os metadados da concessão e abrir a revisão autorizada, em leitura. |
| `read_and_local_turn` | As operações de `read` e, em etapa posterior, anexar a revisão a um turno local que a selecione explicitamente. |

A chave de origem, o conteúdo da nota e as classes de ferramenta continuam
sob suas políticas próprias. A concessão é intransferível e somente de
leitura. Os endpoints existentes de memória, busca privada e `recall_key`
continuam resolvendo chaves no perfil atual. A descoberta de notas
compartilhadas usa a referência opaca de concessão e um catálogo próprio,
paginado e vinculado ao destinatário. A resposta do catálogo inclui origem,
chave, revisão, horário, prazo e permissão. O valor segue por leitura
explícita. Uma resposta expirada, revogada ou fora do destinatário é `404`
sem detalhe sobre a existência da nota ou concessão. A entrada sem sessão
válida recebe `401`. O modo legado recebe `403` nas operações compartilhadas.

## Revisão, vigência e concorrência

A proposta atribui a cada nota uma revisão opaca. A migração atribui
revisões às notas existentes sob transação. Cada gravação aceita, incluindo
mudança de prazo, recebe uma revisão nova. Excluir e recriar uma chave
também gera outra revisão, inclusive no mesmo milissegundo. A concessão
referencia `(perfil de origem, chave, revisão)` e guarda somente metadados.
Uma revisão substituída deixa suas concessões indisponíveis. Para compartilhar
a versão atual, o dono confirma essa versão em nova ação explícita.

O pedido de emissão identifica a revisão esperada, destinatário, escopo,
prazo absoluto e chave de requisição. Uma revisão divergente recebe `409`.
O prazo deve ser futuro, de até 30 dias, e limitado ao prazo da nota quando
existir. Uma repetição idêntica e vigente da mesma chave retorna a mesma
concessão. Parametrização divergente ou repetição de uma concessão revogada
recebe `409`. A identidade da operação inclui emissor e filiação. O ID da
concessão é aleatório, validado por unicidade, e serve de referência sob
autenticação. O registro de revogação preserva a deduplicação até o prazo
original. Depois desse prazo, repetir o pedido original falha na validação
temporal. Uma nova concessão recebe outro ID.

O recorte inicial propõe até 32 concessões ativas por perfil emitente e
por perfil destinatário, até 128 registros pendentes de limpeza por perfil
emitente e páginas de no máximo 16 resultados. A coleta em lotes pode
remover metadados vencidos após o prazo original. A leitura decide vigência
independentemente da coleta. Usa um único instante UTC do servidor e exige
`now_ms < expires_ms` tanto para a concessão quanto para a nota com prazo.

Criação, revogação, alterações da nota e admissões são ordenadas por
`BEGIN IMMEDIATE`. Leitura direta valida filiações, sessão, revisão, prazo
e permissão no snapshot de uma instrução de leitura. A barreira de sessão
cobre a validação e a operação SQLite. Revogação anterior a uma leitura ou
admissão impede o uso. A revogação não recupera conteúdo entregue antes.
O backup pode conter registros históricos. A restauração gerenciada abre
o banco restaurado para tráfego somente após invalidar as concessões
restauradas na cópia de trabalho. A política de retenção dos backups segue
o contrato próprio do armazenamento.
[Retenção](profile-memory-retention.md) · [Backup](../../src/backup.rs)

## Admissão e histórico de um turno compartilhado

A referência compartilhada é explícita e pertence a uma operação de
turno própria, habilitada apenas para inferência local por perfil após
qualificação. A referência entra no fingerprint de idempotência. Sessão,
permissão `read_and_local_turn`, revisão, prazo, política do provedor e
reserva de execução precisam estar válidos na transação de admissão.
O prazo do turno é o menor entre o limite operacional e os prazos da nota
e da concessão. Uma admissão confirma a autorização para aquele snapshot.
Cancelamento e limite operacional continuam aplicáveis ao processamento
em andamento. A nota entra como dado de confiança limitada e não concede
poderes de ferramenta ou acesso a provedores externos.

O recibo compartilhado registra a referência da concessão, origem, chave,
revisão, instante de admissão, prazo efetivo, estado e métricas disponíveis.
O valor existe apenas no snapshot de despacho. Como uma saída gerada pode
repetir o conteúdo da nota, a saída desse recorte só é transmitida à sessão
admitida. O histórico guarda metadados e estado. O namespace do recibo
vincula destinatário, perfil, filiação, sessão de agente e chave de pedido.
Outra conta do mesmo perfil fica fora do namespace de leitura e de replay.
Uma repetição do pedido admitido devolve o recibo histórico sem despachar
de novo. A mudança da referência com a mesma chave causa `409`. Os campos
legados de recibo e o replay privado conservam a semântica atual.

## Sequência e verificação

| Incremento | Aceitação |
| --- | --- |
| Store | Revisão única, concessões de leitura pinadas, limites, migração, deduplicação, corrida com edição ou revogação e restauração sem concessão ativa. Acesso controlado por identidades fornecidas pelo chamador. |
| Identidade e API | Validar dono e destinatário, filiação, revogação tardia, uniformidade do `404`, autorização nas rotas segregadas e logs sanitizados em loopback. |
| Studio | Revisão explícita de origem, nota, destinatário, permissão e prazo. Descoberta segregada e leitura por seleção, com verificação por teclado em desktop e smartphone. |
| Turnos locais | Negar concessão `read`, filiação vizinha e grant vencido ou revogado. Receber snapshot localmente quando autorizado, aplicar prazo e cancelamento, testar idempotência e persistir apenas metadados. |

Os casos Python modelam o contrato em SQLite. A infraestrutura de produção
desse lote permanece com o escopo privado existente. A integração de
turnos, a imposição de limites no Rust e as rotinas de restauração ainda
serão testadas com o binário de cada incremento.
[Casos executáveis](../../tests/test_memory_sharing_contract.py) ·
[Evidências](evidence/profile-memory-sharing-contract.json) ·
[ADR](../decisions/0011-profile-memory-sharing.md)

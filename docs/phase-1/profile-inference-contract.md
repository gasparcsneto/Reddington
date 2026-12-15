# Inferência local autenticada por perfil

**Estado** · Proposta do incremento C24. O modelo de referência exercita
as regras de decisão. O código do runtime é o do SHA de referência
`7b0fd99609500c75b45338135d05678d10bf0ec3`.

## Evidência de partida

| Capacidade | Evidência e limite |
|---|---|
| Inferência local | O ensaio offline da Continuidade 006 registrou texto de um GGUF real no Chromium, cancelamento seguido de nova geração e contadores de um prompt. Esse ensaio usou o caminho de operador em modo legado. [Evidência fixada](evidence/continuity-006-offline.json) |
| Identidade | O middleware limita as rotas de perfil. `/api/inference` fica fora da lista, e o catálogo de modelos só expõe `llama-local` ao operador ou no modo legado. A sessão HTTP tem revogação independente da sessão lógica do agente. [Identidade](../../src/identity.rs) · [Rotas](../../src/main.rs) |
| Persistência e contexto | `AgentProvider` é síncrono e reservado ao provedor determinístico dentro da operação transacional. O turno seleciona uma skill por referência e geração. A memória pertence ao perfil. [Provedor](../../src/agent.rs) · [SQLite](../../src/sqlite.rs) · [Admissão de skills](skills-turn-context.md) |
| Transporte | O supervisor abre um processo Python com ambiente limpo e limites. O adaptador envia uma mensagem de usuário ao llama.cpp em IPv4 loopback e aceita apenas streaming textual. A configuração atual usa um slot, timeout total de 45 s, 4.096 bytes de prompt, 128 frames e 96 tokens de saída solicitados. [Supervisor](../../src/inference.rs) · [Adaptador](../../integrations/llama_stream.py) |

## Superfície e autoridade

O operador configura a ponte local e concede explicitamente seu uso
a perfis cadastrados. A lista de concessões começa vazia. Uma rota
inexistente, desabilitada ou indisponível gera erro explícito. O cliente
escolhe o modo de execução pelo catálogo autenticado. Caminho do binário,
porta e política do modelo pertencem à configuração confiável do servidor.
Um perfil só pode operar em sessões lógicas dentro de seu escopo.
O stream pertence à sessão de login que o iniciou, inclusive quando há
contas distintas associadas ao mesmo perfil. A consulta posterior é um
recurso do perfil.

| Operação proposta | Contrato |
|---|---|
| `GET /api/models` | Anuncia a capacidade de inferência por perfil somente quando concedida e configurada. Expõe limites reais conhecidos. Descoberta é informativa e o despacho refaz a verificação. |
| `POST /api/agents/{profile}/{session}/model-turns` | Corpo estrito com `request_key`, `input` e, opcionalmente, `recall_key` e `skill` com referência e geração. Um novo turno admitido abre `202` com NDJSON. Uma repetição idêntica de chave registrada retorna `200` com estado e recibo consultável. Mudança de pedido sob a mesma chave retorna `409`. |
| `GET /api/agents/{profile}/{session}/model-turns/{request_key}` | Consulta o estado e, se confirmado, o resultado final, sob sessão viva do mesmo perfil. É possível consultar resultados anteriores quando o modelo está desligado. Fragmentos anteriores não fazem parte da resposta. |

Uma sessão ausente ou encerrada recebe `401`. Acesso de outro perfil,
operador, modo legado ou POST sem concessão recebe `403`. Campos de
ferramenta, URL, comando, configuração de modelo e alteração de memória
são rejeitados. A disponibilidade de tools é zero neste transporte,
inclusive para sugestões em deltas do peer ou no texto do modelo.
O endpoint de inferência efêmera e o agente determinístico seguem seus
contratos atuais.

A chave é única por `(perfil, sessão lógica, request_key)` no registro
de inferência. A vinculação do pedido usa uma serialização canônica
versionada de entrada, seleções e provedor lógico. Guarda-se o digest
no banco privado para comparação, sem expor o digest do prompt à API
ou em logs. O recibo vincula o perfil, a sessão, o provedor, o identificador
da configuração admitida, a tentativa e os metadados de contexto. O
digest identifica repetições de pedido, inclusive quando o catálogo de
modelos ou o conteúdo da memória muda.

## Admissão e contexto

1. Verificar forma e tamanho do pedido e autenticar a sessão do perfil.
   Uma chave registrada pode ser consultada mesmo com o slot ocupado.
   A rota de envio revalida a concessão do modelo e a geração de skill
   também para repetição com skill. Use a rota de consulta para resultados
   já autorizados e confirmados.
2. Para uma chave nova, tentar reservar o slot antes de criar o registro.
   Se ocupado, responder `429` sem criar uma linha. Em concorrência com
   uma admissão ainda em voo, `429` pode preceder a visibilidade da chave.
   Reconsultar em uma transação protegida antes de inserir.
3. Sob a barreira de sessão viva e em transação SQLite curta, confirmar
   o perfil e a referência imutável da skill publicada e concedida na
   geração fornecida. Carregar o conteúdo da própria skill e, se indicada,
   a memória exata pelo par perfil/chave. Uma seleção de memória ausente
   recebe `404`. Registrar a tentativa, seu prazo e
   a proveniência. Para memória, registrar chave e horário observado da
   atualização. Esse horário é informativo. O valor é copiado na operação
   de admissão, sem releitura para a mesma tentativa.
4. Encerrar a transação e liberar a barreira de identidade antes de
   iniciar o peer. Revalidar o login no despacho. O instantâneo autorizado
   na admissão acompanha a tentativa e fica em memória de processo.
   Uma revogação posterior de skill impede novas admissões. Um dado já
   entregue ao modelo local não pode ser recolhido. O histórico confirmado
   continua privado ao perfil.
5. Compor o contexto em seções serializadas com comprimento e origem
   explícitos. A embalagem pode ser um único objeto JSON como mensagem
   de usuário em v1. O adaptador recebe apenas entrada e anexos textuais
   autorizados. Skill e memória são dados com confiança limitada. O modelo
   pode interpretá-los de maneira inesperada, por isso nenhum conteúdo ou
   resultado pode conceder permissões ou selecionar uma ferramenta.

O limite de 4.096 bytes aplica-se ao prompt UTF-8 efetivamente enviado,
inclusive a embalagem e os anexos. O servidor recusa o excesso antes
do despacho, sem truncar silenciosamente. A capacidade de contexto em
tokens é independente desse teto. Antes de habilitar anexos, o teste do
adaptador deve verificar que o peer escolhido recusa overflow do contexto
efetivo, incluindo o template de chat e a reserva de saída, ou medir essa
contagem com um método validado para o template. Até haver evidência,
`context_tokens` permanece desconhecido e os anexos ficam indisponíveis
na rota de inferência. A saída mantém o máximo de 96 tokens solicitados,
128 frames e 16 KiB por frame, com limite total proposto de 64 KiB de
texto aceito e fila de até quatro frames. Contadores de tokens ausentes
continuam ausentes, mesmo quando há métricas de bytes ou latência.

## Ciclo de execução e recuperação

A admissão cria uma tentativa `running`. Ocorrências terminais possíveis
são `succeeded`, `cancelled`, `failed` e `interrupted`. O stream contém
identidade de tentativa, fragmentos de texto e, se ainda conectada a
sessão, a confirmação ou erro terminal. Os fragmentos são provisórios.
Uma conclusão válida do provedor passa por uma transação curta que
revalida a sessão e confirma por tentativa atual, estado `running` e
prazo vigente. Só depois desse commit sai o evento de sucesso. O perfil
pode consultar a confirmação em uma nova sessão de login.

- Logout, substituição ou expiração de login encerram o stream e
  cancelam a tentativa. O supervisor observa invalidação mesmo sem
  fragmentos, e o stream verifica a sessão também antes de devolver
  fragmentos pendentes. Bytes já enviados pela rede podem ter chegado.
- O botão de cancelamento cancela a conexão. O supervisor interrompe e
  recolhe o adaptador e fecha o socket local. A vaga é devolvida após
  recolher o processo. O ensaio do peer comprova se houve interrupção
  do trabalho do modelo ou apenas liberação do adaptador.
- Timeout, falha ou evento inválido finalizam com categoria estável.
  A supervisão preserva o prazo mesmo quando o cliente lê devagar.
  Um encerramento tardio perde a comparação de estado e tentativa.
- Após queda do servidor, a retomada converte tentativas vencidas sem
  confirmação em `interrupted` mediante atualização condicional.
  Tentativas ainda dentro do prazo podem permanecer consultáveis como
  `running` até a expiração. Nenhuma reabre o processo com a mesma
  chave. O primeiro recorte usa um supervisor de inferência por banco.
- O registro persiste metadados e somente a resposta final confirmada,
  com contadores quando informados. Corpo bruto, anexos, fragmentos,
  valores de memória e credenciais ficam fora de auditoria. A resposta
  do modelo é dado privado e pode refletir texto usado como contexto.
  Excluir uma nota de memória não equivale a apagar resultados históricos.

## Plano de aceitação

| ID | Cenário | Camada e resultado esperado |
|---|---|---|
| PI-01 | Perfil habilitado, perfil vizinho, operador, logout e login substituído | Store e HTTP. Só o perfil autorizado admite; a barreira impede autoridade capturada antes da revogação. |
| PI-02 | Skill revogada e concedida de novo com o mesmo digest; memória ausente, alterada ou de outro perfil | Store e HTTP. Geração anterior é recusada; o instantâneo pertence ao perfil; o operador não injeta anexos. |
| PI-03 | Duas conexões com a mesma chave; pedido divergente; slot cheio | Duas conexões SQLite. Uma admissão, resultado recuperável, conflito e espera explícitos, nenhuma execução automática extra. |
| PI-04 | Logout sem chunks, cancelamento, timeout, resposta tardia e encerramento do servidor | Fixture local e relógio de teste. Stream encerra, tentativa fica terminal, slot volta após limpeza, resposta tardia fica sem commit. |
| PI-05 | Campo de ferramenta, delta de chamada, limite de bytes, frame excessivo, overflow de contexto e falta de contadores | Fixture de protocolo. Validação e falha de transporte em vez de execução de ferramentas ou uso fictício. |
| PI-06 | Nova autenticação e consulta após resposta confirmada | Store e HTTP. Só o perfil consulta o resultado privado; um caso de falha mantém somente metadados. |
| PI-07 | Um prompt real de perfil com streaming, cancelamento e turno seguinte | CPU e Chromium em loopback. Use os hashes existentes para binário e GGUF e registre o SHA candidato. Diferencie fixture, emissão do provedor, persistência e medição de tokens. |

O modelo executável `python3 -m unittest discover -s tests -p 'test_profile_inference_contract.py'`
exercita as decisões serializadas de PI-01 a PI-04 e PI-06.
O próximo lote materializa admissão, estados e consulta no SQLite.
Depois, a ponte supervisionada e o Studio exercitam os cenários de
protocolo e de modelo real.

[ADR sobre inferência e persistência](../decisions/0008-profile-inference.md) ·
[Checkpoint RADES](../rades/profile-inference-contract-state.json)

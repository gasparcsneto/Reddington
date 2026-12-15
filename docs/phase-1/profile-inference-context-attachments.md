# Memória e skills na inferência local por perfil

O perfil habilitado pode enviar `recall_key` e `skill` em
`POST /api/agents/{profile}/{session}/model-turns` quando a ponte
oferece `context_attachments: true` em `GET /api/models`. A habilidade
usa sua referência com digest e a geração da concessão. A memória
usa uma chave do próprio perfil. O SQLite resolve ambos no mesmo
instantâneo de admissão. A política de contexto verificado é
pré-requisito para anexos.

A ponte usa uma única mensagem de usuário em JSON, com o pedido
e objetos de referência para a memória e a skill. O objeto de skill
leva a referência imutável. A nota leva chave, horário e valor.
A geração da concessão fica no recibo da tentativa. A composição
escapa os sinais angulares no texto serializado e preserva seus
valores ao decodificar o JSON. A ponte verifica a presença literal
da mensagem no template renderizado e compara a tokenização do
corpo com e sem interpretação de tokens especiais. Só então conta
o prompt completo com a reserva de 96 tokens. O limite de 4.096
bytes se aplica à mensagem serializada antes de abrir a ponte.

O mesmo registro conserva contexto e resultado por perfil. Revogar a
skill e conceder o mesmo digest em uma nova geração invalida pedidos
com a geração anterior. Os campos de proveniência guardam referências e
horário. A resposta do modelo pode refletir dados autorizados do contexto.
A concessão de ferramentas é independente. A geração de texto continua
sem ferramentas declaradas e a ponte recusa deltas de ferramenta.

## Evidência reproduzível

- `python3 tests/profile_context_attachments_smoke.py` usa um peer HTTP
  simulado em loopback. Os casos cobrem memória e skill de outro perfil,
  ausência de verificação, geração revogada, integridade do texto
  reservado, divergência de template e tokenizer, excesso em bytes e
  tokens e recusa de uma chamada de ferramenta.
- `python3 tests/profile_context_attachments_smoke.py --real` usa os
  artefatos fixados e o namespace de rede descritos no
  [ensaio do orçamento](local-model-context-guard.md). Execute antes
  `cargo build --locked`. O turno real carregou uma nota gravada antes de
  nova autenticação e uma skill concedida, e confirmou uma única geração
  via llama.cpp. O provedor informou 247 tokens de entrada e 59 de saída.

O Studio permite selecionar a nota e a revisão para esse turno.
[Contexto e recibos no Studio](studio-profile-context.md)

[Relatório experimental](evidence/profile-inference-context-attachments.json) ·
[Checkpoint RADES](../rades/profile-inference-context-attachments-state.json)

# Continuidade 006 · Inferência offline e retomada

## Inferência e operação aprovada

O Studio oferece um provedor opcional `llama-local`. O servidor local do
Reddington abre um adaptador Python com ambiente limpo. O adaptador acessa
`127.0.0.1` em uma porta definida pelo operador. A requisição aceita texto.
As respostas são texto em stream, estado de conclusão e, quando enviados
pelo provedor, os contadores de uso. O cliente pode interromper o stream.
A interrupção fecha o adaptador, o socket HTTP e a vaga local. O servidor
limita a uma geração simultânea, 45 segundos, 4 KiB de prompt e 128 eventos.
O adaptador limita a 96 tokens de saída solicitados ao servidor de modelo.
O limite real de contexto pertence à configuração do modelo.

A seção **Tool approval** aparece quando o broker de efeitos está configurado.
A proposta do operador referencia uma execução concluída e um turno salvo. A
decisão mostra revisão, perfil, ação e referência da reserva. O broker
verifica a permissão e só despacha após a aprovação. A inferência de texto
não ganha permissões de ferramenta. Logs de auditoria continuam sem payload.
A autenticação do operador e o acesso à memória por identidade são o próximo
incremento. A UI registra o turno determinístico no banco. O stream de modelo
é efêmero no recorte atual.

[Studio e inferência](../../web/index.html) · [Supervisor de inferência](../../src/inference.rs) ·
[Adaptador llama.cpp](../../integrations/llama_stream.py)

### Reprodução

Use o binário CPU do llama.cpp `b7966` e a conversão pública Apache-2.0
`SmolLM2-135M-Instruct-Q4_K_M.gguf`. Os binários e pesos são dados de teste
externos e não fazem parte do repositório. Confira o hash antes de executar.
Inicie o servidor de modelo em loopback, com contexto 768, um slot e sem GPU.
Configure `REDDINGTON_LLAMA_PORT` e `REDDINGTON_MODEL_BRIDGE` com o caminho
absoluto para `integrations/llama_stream.py`. O smoke cria o servidor, o
banco, o receptor e as configurações temporárias automaticamente quando
`REDDINGTON_TEST_LLAMA` e `REDDINGTON_TEST_GGUF` apontam para os artefatos.

```sh
cargo build --locked
python3 tests/local_model_smoke.py
```

O ensaio usou Bubblewrap com namespace de rede separado. O Chromium e os
dois serviços compartilharam apenas o loopback interno. Confirmou stream
real, cancelamento pelo botão e um novo prompt concluído. A reserva negada
não chegou ao receptor. A reserva aprovada chegou e foi confirmada. Em um
dos prompts, o provedor informou 43 tokens de entrada e 96 de saída. A
qualidade semântica das respostas não foi medida.

[Binário](https://github.com/ggml-org/llama.cpp/releases/tag/b7966) ·
[Modelo fixado](https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/tree/09816acd5d99df7be770d85ea30822623dab342c) ·
[Evidência](evidence/continuity-006-offline.json)

## Retomada entre sessões

`python3 -m rades.handoff` valida o hash do plano, verifica o fechamento das
dependências e exibe a próxima tarefa. Com `--pr N`, a ferramenta consulta
os PRs ativos, autentica o comentário permanente do proprietário, valida
a CI do SHA exato do PR em rascunho e exige checkout limpo no mesmo SHA.
O comando devolve metadados estruturados. Textos de PR e comentários são
dados para revisão autorizada e não entram em comandos nem concedem privilégios.

`--claim` usa a transação do ledger e pede ao GitHub uma referência
nova em `refs/heads/rades/claims/<tarefa>`, apontando para o SHA atestado. O
GitHub recusa uma segunda criação da mesma referência, inclusive de outro
executor. O recibo só autoriza um primeiro lote. Uma falha ambígua de rede ou
um recibo existente interrompe o despacho sem repetir a operação. A retomada
de um lote encerrado sem conclusão exige reconciliação no PR, checkpoint e uma
nova tarefa com hipótese corretiva. O recibo permanece como evidência.

A reserva privada local expira após 15 minutos. Até duas aberturas em 24
horas são aceitas por ledger. O arquivo SQLite e o token privado de lease
ficam fora do Git. O comando de claim emite o token apenas para o operador
local, que deve capturar a saída em arquivo privado. A CI valida o plano e
não solicita um claim nem chama IA.

| Alternativa | Verificação |
|---|---|
| Objetivo nativo do Codex | Aceito neste thread. O estado ativo expressa o objetivo. A persistência do objetivo por si só não demonstra uma nova sessão Cloud. |
| Codex CLI local | `codex exec`, JSON e retomada por ID constam na ajuda instalada. Um runner habilitado pode operar com sandbox e um checkpoint do GitHub. |
| Codex Cloud CLI | `codex cloud exec --env` aparece como experimental. A consulta somente leitura retornou HTTP 401, mesmo com status de login local. Nenhum ambiente reutilizável foi confirmado por esse CLI. |
| SDK oficial | O SDK oferece uma opção de integração quando o CLI e a autenticação estiverem confirmados. A introdução do SDK não resolve a disponibilidade do runner. |
| GitHub Actions | Valida push candidato do PR pelo SHA. Jobs por agenda e `workflow_run` dependem de configuração na branch padrão e de limites de runner. A ação que executa Codex exige autenticação própria. |
| Runners e filas | Um único executor persistente com GitHub e Codex autorizados pode adotar o ledger e a seleção já verificados. Uma agenda recorrente de código exige prova de acesso e exclusividade entre sessões. Comentários não foram tratados como gatilhos automáticos. |

[Modo não interativo](https://developers.openai.com/codex/noninteractive) ·
[SDK oficial](https://developers.openai.com/codex/sdk) ·
[Ação GitHub e autenticação](https://developers.openai.com/codex/github-action) ·
[Checkpoint RADES](../rades/continuity-006-state.json)

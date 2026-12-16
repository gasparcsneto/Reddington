# Roteamento ICM com o modelo local fixado

O ensaio executou Reddington e llama.cpp b7966 em CPU e em um namespace
isolado com apenas loopback. Os hashes do servidor e do GGUF foram
comparados ao inventário já usado nos testes de inferência. A política
guardada usou 768 tokens de contexto e 96 de saída. Cada condição usou
o mesmo prompt sintético, o mesmo perfil e as mesmas fontes persistidas.
Foram três séries com as condições manual completa, roteada completa e
roteada seletiva. Cada turno recebeu uma chave exclusiva.

| Condição | Conteúdo de anexos | Tokens de entrada | Tokens de saída |
| --- | ---: | ---: | ---: |
| Manual com memória e skill | 524 bytes | 350 | 96 |
| Rota com memória e skill | 524 bytes | 350 | 96 |
| Rota com apenas memória | 27 bytes | 133 | 28 |

O recibo persistido e o evento terminal retornaram os mesmos contadores
de tokens reportados pelo provedor. Em cada série, a exclusão da skill
reduziu 217 tokens de entrada e 497 bytes de anexos. A rota completa
teve o mesmo custo de entrada da seleção manual com fontes equivalentes.
O cliente recebeu texto em streaming nos nove turnos. Depois da
revogação da skill, uma nova tentativa roteada com essa skill recebeu
403 antes de qualquer geração adicional.

Os resultados medem um único modelo e uma única fixture em build debug.
As saídas dos turnos completos atingiram o limite de geração. O ensaio
não mede qualidade de respostas, latência comparativa ou consumo de
tokens do RADES. O provedor apresenta tokens de entrada e saída; os
bytes de anexos contabilizam somente o texto selecionado pelo roteador.

## Reprodução

Use binário debug do candidato, o arquivo local do llama.cpp e os pesos
fixados na Continuidade 006. Execute `tests/icm_local_model_smoke.py`
com `REDDINGTON_TEST_LLAMA_ARCHIVE` e `REDDINGTON_TEST_GGUF` em
namespace isolado. A opção `--repetitions` aceita de uma a três séries.

[Protocolo e medições](evidence/icm-local-model-qualification.json)

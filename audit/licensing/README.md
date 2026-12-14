# Licenciamento e política de implementação independente

## Referências fixadas

| Material | Revisão auditada | Resultado |
|---|---|---|
| n8n | n8n@3.5.6 | Sustainable Use License 1.0 para o escopo indicado no arquivo raiz. Restrições de uso próprio interno ou pessoal/não comercial e redistribuição gratuita para fins não comerciais. Exceção Enterprise para os padrões `.ee.` no nome de arquivo e `.ee` no diretório. O texto também limita conteúdo de outras branches e preserva licenças de terceiros. |
| n8n Enterprise | n8n@3.5.6 | Exige licença válida para o uso correspondente. Validar extensão contratual antes de qualquer uso sujeito a ela. A pesquisa desta fase não concede direitos de reutilização. |
| Hermes | v1.0.3 | MIT no arquivo raiz, com atribuição Nous Research © 2025 e aviso a preservar. A nota de OAuth veda reutilização do cliente Google Cloud da Nous. Verificar avisos e termos no caminho e nas dependências de qualquer componente candidato. |

[Licença n8n](https://github.com/n8n-io/n8n/blob/e0804bab8702a0a0313b632e4180f3a3cfff4226/LICENSE.md) · [Enterprise](https://github.com/n8n-io/n8n/blob/e0804bab8702a0a0313b632e4180f3a3cfff4226/LICENSE_EE.md) · [Licença Hermes](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/LICENSE)

A amostra Hermes confirmou `plugins/security-guidance/LICENSE` Apache-2.0 com NOTICE, `skills/productivity/pdf/LICENSE` MIT Nous Research 2026, `optional-skills/software-development/ast-grep/LICENSE` MIT com atribuição própria e `apps/desktop/public/licenses/fonts/MonaSans-OFL.txt` OFL 1.1 com nome reservado. Essas exceções exigem revisão por arquivo. Diretórios de skills, plugins, fontes, binários e patches não herdam automaticamente a licença declarada no manifesto principal.

## Dependências relevantes

Versões identificadas nos lockfiles e manifestos. Licença declarada confirmada em metadados dos registros públicos nessas versões. Bull é também aplicado com patch upstream no lockfile n8n; o patch precisa de revisão separada caso haja interesse nele.

| Ecossistema | Pacotes e versões verificadas | Termos declarados |
|---|---|---|
| npm | vue 3.5.26, @vue-flow/core 1.48.0, bull 4.16.4, ioredis 5.3.2, express 5.2.1, pg 8.21.0, langchain 1.2.30 | MIT |
| PyPI | anthropic 0.125.0, mcp 2.3.0, fastapi 0.133.1, pydantic 2.14.1, croniter 6.2.4 | MIT |
| PyPI | openai 2.54.0 | Apache-2.0 |
| PyPI | httpx 0.28.1 | BSD-3-Clause |

Redis servidor, PostgreSQL servidor, imagens e serviços hospedados têm termos de seus próprios artefatos, independentes dos clientes analisados. A amostra cobre editor, HTTP, filas, acesso ao banco, modelos, MCP e agenda. O gate de uma integração futura exige SBOM da distribuição (transitivas, versões/plataformas, extras, imagens, avisos, ativos e ofertas de código quando aplicáveis), verificação de condições de provedor e revisão humana.

[Lockfile n8n](https://github.com/n8n-io/n8n/blob/e0804bab8702a0a0313b632e4180f3a3cfff4226/pnpm-lock.yaml) · [Lockfile Hermes](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/uv.lock) · [npm](https://registry.npmjs.org/) · [PyPI](https://pypi.org/)

## Fluxo de autoria

1. Pesquisa registra versão, canal, unidade de evidência, entradas, resultados e limites em `audit/`. Trechos restritos, arquivos-fonte, suites, layouts e ativos upstream ficam fora dos artefatos de implementação.
2. Especificação descreve contratos e critérios de aceitação a partir de comportamentos e fontes públicas, com fixtures próprias e proveniência por ID. Trate implementações internas vistas durante auditoria como material de análise.
3. Implementação usa a especificação aprovada, designs originais e dependências próprias. Revisão de similaridade e licença acompanha o PR. Registre exposição a fontes restritas e encaminhe dúvidas à revisão humana antes do código de produto.
4. Proposta de reutilização Hermes exige caminho, SHA, licença, avisos, SBOM, origem, condições de distribuição e aprovação humana. Formalizar a licença de Reddington é decisão do responsável pelo projeto.

O PNG da identidade visual veio do anexo do usuário. [Identidade visual](../../branding/README.md)

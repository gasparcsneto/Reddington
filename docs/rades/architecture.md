# RADES · infraestrutura mínima

RADES coordena o desenvolvimento em um ledger independente do produto. O plano público define objetivos, papéis, prioridades, dependências e critérios. SQLite guarda tentativas, estado, hipóteses, falhas, checkpoints, data de expiração e referências. Artefatos versionados carregam evidências, hashes, decisões, SHAs, testes, métricas e a próxima ação. O ledger só guarda referências públicas curtas. [ADR](../decisions/0002-rades-sqlite.md)

```mermaid
flowchart LR
    Plan[Plano versionado] --> DB[(Ledger SQLite)]
    DB --> Claim[Seleção por dependência e prioridade]
    Claim --> Work[Operador ou pesquisador autorizado]
    Work --> Validate[Critério e validação]
    Validate --> DB
    Work --> Checkpoint[Checkpoint e referências de evidência]
    Checkpoint --> DB
```

Uma transação `BEGIN IMMEDIATE` ordena claims, e um índice garante um único estado running. O lease é um token de fencing do ledger. O prazo permite recuperação operacional. A prioridade é ordem de número menor primeiro e ID como desempate. A validade do critério é atestada pelo operador com referência de evidência. A ferramenta fornece transições e supervisão; decisão de delegar, orçamento externo, classificação automática e ações remotas ficam com o operador.

O próximo passo roda manualmente por sessão, com o snapshot público de estado como ponto de encontro. O SQLite só é autoridade de processo enquanto disponível naquela instalação. Para trabalho contínuo real será necessário integrar um acionador autorizado com verificação de orçamento, sinais de parada e responsável.

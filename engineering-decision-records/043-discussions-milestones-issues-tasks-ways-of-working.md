---
type: process
status: accepted
---

# Discussions, Milestones, Issues, Tasks ways of working and workflow

This document describes how we manage the workload using a simple process for handling new items and GitHub as a management tool and window on the  Amaru release artifacts are built, drafted, published, and distributed.

For those who prefer a set of slides, [here is the IPFS version](https://amaru.mypinata.cloud/ipfs/bafybeig4bltrisksrotnn7m27gpngfuf7rkxqnvmxebl34zldl3zt2phi4)

This process relies upon three major ideas:
1. The person who opens an Issue is accountable to drive the result to the end,
2. We are optimistic when planning, we take the earliest we think is possible while creating the issues and tasks,
3. We are realistic, when we revise the priorities we adjust the delivery target to what's feasible given the conditions, the people involved and their availability.

## Context

Amaru has had a minimalistic organisation relying on milestones and having contributors self organize their work to achieve them.
Given the size of the project and the objectives set, this setup was efficient until now.

Now that Amaru will be an anchor for the Cardano ecosystem our development cycle / reactivity to problems needs to be more structured.
Although, we want to keep the minimalistic mindset of the project and be able to have an overview of ongoing activities, priorities set, and welcome new features to the delivery plan.

This process is designed using [the Mythical man month](https://en.wikipedia.org/wiki/The_Mythical_Man-Month) lessons learned and [the Lean Startup](https://en.wikipedia.org/wiki/Lean_startup) principles.

## Decision

We will use [GitHub discussions](https://github.com/pragma-org/amaru/discussions) for mapping out problems, ideas and potential features before putting them into the development pipeline.  

We will use [GitHub Features and Tasks Issues types](https://github.com/pragma-org/amaru/issues) for allocating and managing all the activities to better synchronize on priorities and decide on next big steps for Amaru.   

We will assign roles within that environment to guarantee the work is delivered in a timely fashion and is highly qualitative from a software engineering perspective.

[This issue is an example of a Feature, attached with tasks and a milestone that we will aim to create for each big piece of work forecasted](https://github.com/pragma-org/amaru/issues/1826)

### Discussions

[GitHub discussions](https://github.com/pragma-org/amaru/discussions) are used to define the ideas, the problems and the possible solutions, 3 status are possible:
1. Problem Statements 
"This needs to be solved, but I'm not sure yet how" 
"This doesn't work the way it's supposed to, we need to look into it“

2. Ideas / Solution design 
"I have a defined vision of a solution, but not yet a commitment to achieve it“
"I'm not sure of the timeline and impact of this design"

3. Specified Feature (Backlog) 
"This has been reviewed by the Amaru team and deems worthy of delivering“
"I have a first estimate of the impact and time this will require to deliver"

Some basic rules related to Discussions:
- It’s up to the creator of the discussion to change the category of the discussion whenever the criteria of the next category are filled
- Problems & Ideas live their own life asynchronously and we review every Tuesday the Specified features promotions

### Issues

[GitHub Issues](https://github.com/pragma-org/amaru/issues) are mapping out the agreed solutions and showcase the delivery targets set

#### Features 

Encapsulates the “Epic level overview” of work to be accomplished, it contains:
- _(optional) Uses a CIP to contextualize the solution design_
- References to the discussions that it originates from
- A list of the "Implementation goals", the impacted design and a breakdown of tasks to be accomplished
- A first estimate of Start & Forecasted End (as a first optimistic estimate, not a commitment)
> This is done through the "Projects" tab 
- A Feature has 4 people name in it as:
> Surgeon:  Writes the code, identifies architecture changes, manages impacts, designs unit tests   
> Co-pilot: Challenges the design, “first reviewer”, “trusted peer”; “the review”  
> Sentinel:  Execute & tests the merged  code and checks conformance and relates to benchmarks  
> Inspector:  Checks the initial requirements coverage & Documents changes OR creates an EDR if necessary
- Once these roles have been agreed, the Feature has 2 people assigned to it: Surgeon & Co-Pilot  

#### Tasks

List a job to be accomplished by the Surgeon and/or the Co-pilot of a Feature
- Motivation & Relationships: Links to the parent feature, describes what’s going to be done
- Assignees: Has at least the Surgeon and the Co-pilot
- Forecast: Has a date at which this will be closed

#### Pull Requests

Once the work is done by the Surgeon & Co-Pilot a Pull Request is opened and the Sentinel & Inspector are assigned as Reviewers and a closing date is forecasted.
Always allocate the Pull Request in the "Projects" property with the Inspector & Sentinel assigned as reviewers 

Some basic rules related to Issues:
- All roles specified in a Feature are different person (if you don’t think it’s useful, this is a Task.)
- You can’t be Surgeon or Co-pilot of more than 2 Feature at the same time


### Milestones

Describes a product upgrade that encapsulates new features, fixes, security fixes
Applicable current scopes milestones:
- Next Release: Placeholder for the next weekly release to prioritize some activities to it
- Dijkstra Minimum Viable scope: First implementation of the features related to the next hard fork (follow the chain - stay up in Musashi)
- Dijkstra Full scope: Full implementation of the features related to the next hard fork (participate actively on Musashi)
- Conway Full scope: Release including all the highest 'known reliability issues' solved
 

Some basic rules related to Milestones:
- We are optimistically planning “the earliest we can achieve” and adjust depending on the context of each task
- Everyone is accountable for analysing milestone clashes and bringing it up with the team 

### Meetings and governance

Every Tuesday at 16:00 CET on the [Amaru Discord](https://discord.com/events/1202416088776712253/1390607383436198010) we have a dedicated meeting for the priorities and triage alignment: 
- We review and adjust the milestones forecasted for the next 3 months
- We align on discussions in ‘(3) Specified Feature (Backlog)’ that should become issues/Tasks
- We solve prioritization and clashes of resources

Every Thursday at 16:30 CET on the [Amaru Discord](https://discord.com/events/1202416088776712253/1495796846788874351) we have a dedicated meeting for the release alignment: 
- We identify the potential outliers of releases and align on the final content to be “urgently merged”
- We review the priorities related to the next two releases
- We solve prioritization and clashes of resources

Asynchronously: 
- Each contributor is free to manage work where he is the Surgeon as he pleases
- Discussions, CIPs and other forums of exchange are considered as inputs for new activities

### Happy path (targeted process)

Here's a representation of a solved problem that goes through the whole process in a few weeks

<img width="1807" height="815" alt="image" src="https://github.com/user-attachments/assets/07f580d9-bdea-46b1-b93f-3f10f7c9ee6b" />

A problem is discussed and a GitHub discussion is created and tagged as [`1_Problem Statements`](https://github.com/pragma-org/amaru/discussions/categories/1_problem-statements)

An idea is proposed and a solution is drafted, the discussion is moved by the owner to a [`2_Ideas / Solution Design`](https://github.com/pragma-org/amaru/discussions/categories/2_ideas-solution-design)

A timeline is aligned with the team and a milestone has been discussed, the discussion is now moved to a [`3_Specified feature (backlog)`](https://github.com/pragma-org/amaru/discussions/categories/3_specified-feature-backlog) waiting to be included in the delivery plan

A [Feature](https://github.com/pragma-org/amaru/issues) is created, the discussion is referenced, the list of "Implementation goals", the impacted design and a breakdown of tasks are included by the Surgeon,  
This feature is attached to a Milestone with a first estimate of the Start date and the Forecasted End in the "Projects" section of the issue,  
The Surgeon names a Co-pilot, an Inspector and a Sentinel for the Feature and assigns his Co-Pilot to the feature created.

[Pull Requests](https://github.com/pragma-org/amaru/pulls) resulting from the coding activities of the Surgeon and his Co-Pilot are generated and the Inspector and Sentinel are assigned as reviewers to the open PR with a target merge date in the Projects section.

All the [Pull Requests are merged](https://github.com/pragma-org/amaru/pulls?q=is%3Apr+state%3Aclosed) the Features and the Tasks can now be closed.

### Caveats to not fall into and a few rule of thumbs

There could be a problem of having interlinked activities, multiple discussions circling back to the same issues and clashes between all the items to choose a solution and define it...
<img width="1802" height="1012" alt="image" src="https://github.com/user-attachments/assets/005532c6-ce21-4235-9234-863d290070b9" />


Here are final guardrails that we will hold each other accountable for: 
- Treat a discussion as requirements to design the specifications of the upcoming Issue and Tasks
- Give perspective on what is impacted by the solution, if you don't know just ask the people working on the project
- While creating a Feature, either identify at least 2 tasks or transform the feature into a Task
- Whenever you start a Feature, Task or Pull Request always plug in an optimistic first estimate of delivery target
- Assign people when needed and always @ them when you do
- Always assign an Inspector and a Sentinel to your open Pull Request as Reviewers with a target merge date

## Consequences

- Amaru now has a clearer perspective on how activities are organised.
- Each item considered by the team has clear ownership.
- Everything we do now has to be timely once it enters the Issues/Pull Request areas.
- We are not perfect, this process is most likely going to evolve, but we believe it's the best next step to be more efficient collectively on Amaru.

This process still has deliberate gaps:

- Currently we are defining a delivery cycle that is constrained only by our own planning, as we are prioritizing software excellence and quality over constrained deliveries,
- If the Cardano network has more regular upgrades we might need to reconsider our delivery cycle and planning.
